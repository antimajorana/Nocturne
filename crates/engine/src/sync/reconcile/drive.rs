//! Two-way notebook sync through one document selected in the system file picker.
//! The native provider owns authorization. Only this document is opened for sync.

#[cfg(test)]
mod move_tests;
mod purge;
mod relocation;

pub(crate) use purge::purge_local_copy;

use super::{StagedDownload, StagedSync, SyncError, SyncReport, SyncStage, local_path_for};
use crate::sync::manifest::{
    LocalEntry, ManifestEntry, SyncManifest, guard_pending_restores, is_excluded_rel_path, load_manifest, make_target_key, scan_local_tree,
    scan_recycled_items, sha256_file, unix_now_secs,
};
use nocturne_model::id::new_id;
use nocturne_store::{Settings, tree};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use unicode_normalization::UnicodeNormalization;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

// Excluded from the local tree by construction. The checkpoint is stored with
// the sync manifest only after the open-page checks and local apply succeed.
const CHECKPOINT: &str = ".drive-revision";
const MAX_HISTORY: usize = 768;
const FORMAT: &str = "nocturne-sync-v1/";
const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const STOPPED: &str = "Google Drive changed during sync. Wait for Drive to finish, then sync again.";

/// Native document implementations read into an app-owned temporary file. Replace
/// checks the original content under the provider's coordinated write access.
pub trait DriveDocument: Send + Sync {
    fn read_into(&self, destination: &Path) -> Result<(), SyncError>;
    fn replace(&self, original: &Path, updated: &Path) -> Result<(), SyncError>;
}

/// Google Drive for desktop and mounted file providers.
pub struct DriveFile {
    path: PathBuf,
}

fn load_checkpoint(path: &Path, target_key: &str) -> Result<SyncManifest, SyncError> {
    let Some(manifest) = load_manifest(path, target_key)? else { return Ok(SyncManifest::default()) };
    let digest = |hash: &str| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    let checkpoint = manifest.entries.get(CHECKPOINT);
    if !checkpoint.is_some_and(|entry| entry.local_sha256 == entry.remote_fingerprint)
        || manifest
            .entries
            .values()
            .any(|entry| !digest(&entry.remote_fingerprint) || (!entry.local_sha256.is_empty() && !digest(&entry.local_sha256)))
    {
        return Err(refused("The local Drive checkpoint is incomplete. Keep both copies, restore the sync history or connect a new sync document."));
    }
    Ok(manifest)
}

fn io_err(e: impl std::fmt::Display) -> SyncError {
    SyncError::Io(format!("Google Drive file: {e}"))
}

fn refused(reason: &str) -> SyncError {
    SyncError::SafetyRefused(reason.into())
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), SyncError> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { Err(SyncError::Cancelled) } else { Ok(()) }
}

/// Page edits are allowed, but swapping one node for another is not. Watch
/// every marker at a guarded path, including absent markers of other kinds.
#[derive(Debug)]
pub(super) enum PageGuard {
    Existing(String),
    Marker(Option<String>),
}

impl PageGuard {
    pub(super) fn check(&self, path: &Path, rel: &str) -> Result<(), SyncError> {
        let valid = match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => match self {
                Self::Existing(id) => relocation::read_note_id(path, rel)?.as_ref() == Some(id),
                Self::Marker(Some(hash)) => sha256_file(path)?.0 == *hash,
                Self::Marker(None) => false,
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => matches!(self, Self::Marker(None)),
            _ => false,
        };
        if !valid {
            return Err(refused(&format!("The page or folder at {rel} moved or changed during sync. Sync again to check the new location.")));
        }
        Ok(())
    }
}

/// A batch can take time to install. Never reuse a previous item's decision
/// about the identity of this item's ancestors. Recheck symlinks as well.
pub(super) fn check_ancestors(root: &Path, guards: &BTreeMap<String, PageGuard>, rel: &str) -> Result<(), SyncError> {
    if guards.is_empty() {
        return Ok(());
    }
    local_path_for(root, rel)?;
    for (i, _) in rel.match_indices('/') {
        for marker in relocation::MARKERS {
            let key = format!("{}/{marker}", &rel[..i]);
            if let Some(guard) = guards.get(&key) {
                guard.check(&root.join(&key), &key)?;
            }
        }
    }
    Ok(())
}

pub(super) fn destination_markers(moves: &[(String, String)]) -> BTreeSet<String> {
    let parents: BTreeSet<_> = moves.iter().flat_map(|(_, to)| to.match_indices('/').map(move |(i, _)| &to[..i])).collect();
    parents.into_iter().flat_map(|dir| relocation::MARKERS.map(|marker| format!("{dir}/{marker}"))).collect()
}

pub(super) fn moved_guards(guards: &mut BTreeMap<String, PageGuard>, from: &str, to: &str) {
    relocation::rekey(guards, from, to, |_, _| {});
}

fn file_outside_notebooks(path: &Path, local_root: &Path) -> Result<(), SyncError> {
    let parent = path.parent().ok_or_else(|| refused("Choose a sync file outside the notebooks folder."))?;
    if parent.canonicalize().map_err(io_err)?.starts_with(local_root.canonicalize().map_err(io_err)?) {
        return Err(refused("Choose a Google Drive location outside the notebooks folder."));
    }
    Ok(())
}

impl DriveFile {
    fn lock_path(&self) -> PathBuf {
        let key = crate::sync::drive_library_key(&self.path);
        std::env::temp_dir().join(format!("nocturne-drive-{key}.lock"))
    }

    pub fn open(path: &Path, local_root: &Path) -> Result<Self, SyncError> {
        file_outside_notebooks(path, local_root)?;
        let metadata = std::fs::symlink_metadata(path).map_err(io_err)?;
        if !metadata.is_file() || metadata.len() > MAX_BYTES {
            return Err(refused("Select a regular Nocturne sync document up to 2 GiB."));
        }
        Ok(Self { path: path.into() })
    }

    /// Create a new, empty sync archive. Never overwrite an existing document.
    pub fn create(path: &Path, local_root: &Path) -> Result<Self, SyncError> {
        file_outside_notebooks(path, local_root)?;
        create_drive_document(path)?;
        Self::open(path, local_root)
    }
}

impl DriveDocument for DriveFile {
    fn read_into(&self, destination: &Path) -> Result<(), SyncError> {
        let mut input = File::open(&self.path).map_err(io_err)?;
        let mut out = OpenOptions::new().create_new(true).write(true).open(destination).map_err(io_err)?;
        if io::copy(&mut Read::by_ref(&mut input).take(MAX_BYTES + 1), &mut out).map_err(io_err)? > MAX_BYTES {
            return Err(refused("The Google Drive sync document exceeds 2 GiB."));
        }
        Ok(())
    }

    fn replace(&self, original: &Path, updated: &Path) -> Result<(), SyncError> {
        let path = self.path.with_file_name(format!(".nocturne-{}.tmp", new_id()));
        let mut out = OpenOptions::new().create_new(true).write(true).open(&path).map_err(io_err)?;
        let result = (|| {
            io::copy(&mut File::open(updated).map_err(io_err)?, &mut out).map_err(io_err)?;
            out.sync_all().map_err(io_err)?;
            drop(out);
            let expected = sha256_file(original)?;
            // A stable local lock coordinates writers even when their libraries
            // and settings live in separate folders. Never sync the lock file.
            let _guard = super::lock_sync_file(&self.lock_path())?;
            if !std::fs::symlink_metadata(&self.path).map_err(io_err)?.is_file() || sha256_file(&self.path)? != expected {
                return Err(refused(STOPPED));
            }
            std::fs::rename(&path, &self.path).map_err(io_err)?;
            if let Some(parent) = self.path.parent() {
                nocturne_store::page::sync_directory(parent).map_err(io_err)?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(path);
        }
        result
    }
}

pub fn create_drive_document(path: &Path) -> Result<(), SyncError> {
    write_archive(path, &new_id(), &[], &mut BTreeMap::new(), None)
}

#[derive(Clone, Debug)]
struct Entry {
    path: PathBuf,
    hash: String,
    size: u64,
    note_id: Option<String>,
}

fn write_archive(
    path: &Path,
    id: &str,
    history: &[String],
    entries: &mut BTreeMap<String, Entry>,
    cancel: Option<&AtomicBool>,
) -> Result<(), SyncError> {
    let out = OpenOptions::new().create_new(true).write(true).open(path).map_err(io_err)?;
    let result = (|| {
        let mut zip = ZipWriter::new(out);
        let mut marker = format!("{FORMAT}{id}");
        for hash in history.iter().take(MAX_HISTORY) {
            marker.push(':');
            marker.push_str(hash);
        }
        zip.set_comment(marker);
        let mut total = 0u64;
        let count = entries.len();
        let mut buf = vec![0_u8; 64 * 1024];
        let mut page_prefix = Vec::new();
        for (rel, entry) in entries {
            check_cancel(cancel)?;
            total = total.saturating_add(entry.size);
            if total > MAX_BYTES || count > MAX_ENTRIES {
                return Err(refused("Google Drive sync supports up to 2 GiB and 100,000 files."));
            }
            zip.start_file(rel, SimpleFileOptions::default()).map_err(io_err)?;
            let mut input = File::open(&entry.path).map_err(io_err)?;
            let mut digest = Sha256::new();
            let capture_id = relocation::page_path(rel).is_some() && entry.note_id.is_none();
            page_prefix.clear();
            let mut len = 0u64;
            loop {
                check_cancel(cancel)?;
                let n = input.read(&mut buf).map_err(io_err)?;
                if n == 0 {
                    break;
                }
                len += n as u64;
                if len > entry.size {
                    break;
                }
                if capture_id {
                    let remaining = relocation::NOTE_ID_PREFIX - page_prefix.len();
                    page_prefix.extend_from_slice(&buf[..n.min(remaining)]);
                }
                digest.update(&buf[..n]);
                zip.write_all(&buf[..n]).map_err(io_err)?;
            }
            if len != entry.size || format!("{:x}", digest.finalize()) != entry.hash {
                return Err(refused("A notebook changed during sync. Please try again."));
            }
            if capture_id {
                entry.note_id = relocation::note_id_from_prefix(&page_prefix, rel);
            }
        }
        let file = zip.finish().map_err(io_err)?;
        if file.metadata().map_err(io_err)?.len() > MAX_BYTES {
            return Err(refused("The Google Drive sync document exceeds 2 GiB."));
        }
        file.sync_all().map_err(io_err)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

fn portable_name(rel: &str) -> bool {
    rel.split('/').all(|segment| {
        if segment.ends_with([' ', '.']) || segment.contains(['<', '>', '"', '|', '?', '*']) {
            return false;
        }
        let base = segment.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        !matches!(base.as_str(), "CON" | "NUL" | "PRN" | "AUX")
            && !(base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && base.as_bytes()[3].is_ascii_digit())
    })
}

fn archive_header(archive: &Path) -> Result<(ZipArchive<File>, String, Vec<String>), SyncError> {
    let invalid = || refused("Select a Nocturne sync document. To use a PDF or picture, open Notebook tools.");
    let input = File::open(archive).map_err(io_err)?;
    if input.metadata().map_err(io_err)?.len() > MAX_BYTES {
        return Err(invalid());
    }
    let zip = ZipArchive::new(input).map_err(|_| invalid())?;
    if zip.len() > MAX_ENTRIES {
        return Err(invalid());
    }
    let comment = std::str::from_utf8(zip.comment()).ok().and_then(|s| s.strip_prefix(FORMAT)).ok_or_else(invalid)?;
    let mut fields = comment.split(':');
    let id = fields.next().filter(|s| s.len() == 20 && s.bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(invalid)?.to_owned();
    let mut history = Vec::new();
    for digest in fields {
        if history.len() >= MAX_HISTORY || digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        history.push(digest.to_owned());
    }
    Ok((zip, id, history))
}

/// A selection validated off the UI thread. Only inspection can mint one.
#[derive(Clone, Debug)]
pub struct VerifiedDrive {
    document: String,
    library: String,
    id: String,
}

impl VerifiedDrive {
    pub(crate) fn for_document(self, document: &str, library: &str) -> Option<String> {
        (self.document == document && self.library == library).then_some(self.id)
    }
}

/// Read the entries and check paths before the old provider grant is released.
pub fn inspect_drive_document(root: &Path, document: &str) -> Result<VerifiedDrive, SyncError> {
    let source = crate::sync::open_drive_document(document, root)?;
    let stage = SyncStage::acquire(root)?;
    let copy = stage.dir.join("selected.zip");
    source.read_into(&copy)?;
    let (zip, id, _) = archive_header(&copy)?;
    let remote = read_archive(zip, &stage.dir, None)?;
    validate_paths(root, &remote.into_keys().collect())?;
    Ok(VerifiedDrive { document: document.into(), library: crate::sync::drive_library_key(root), id })
}

// Compare every component, including ancestor folders with different children.
// APFS and Windows can otherwise merge distinct files or folders by accident.
fn validate_paths(root: &Path, all: &BTreeSet<String>) -> Result<(), SyncError> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for rel in all {
        if !portable_name(rel) || rel.len() > 4096 || rel.split('/').count() > 128 {
            return Err(refused("A name cannot be used on all devices. Rename the file before syncing."));
        }
        local_path_for(root, rel)?;
        for end in rel.match_indices('/').map(|(i, _)| i).chain(std::iter::once(rel.len())) {
            let prefix = &rel[..end];
            let key = prefix.nfc().collect::<String>().to_uppercase().nfc().collect::<String>();
            if end != rel.len() && all.contains(prefix) {
                return Err(refused("A file and a folder have the same name. Rename one before syncing."));
            }
            if seen.insert(key, prefix).is_some_and(|earlier| earlier != prefix) {
                return Err(refused("Two file or folder names are equivalent on another device. Rename one before syncing."));
            }
        }
    }
    Ok(())
}

fn read_archive(mut zip: ZipArchive<File>, stage: &Path, cancel: Option<&AtomicBool>) -> Result<BTreeMap<String, Entry>, SyncError> {
    let invalid = || refused("The selected sync file has invalid contents.");
    let mut remote = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut page_prefix = Vec::new();
    for i in 0..zip.len() {
        check_cancel(cancel)?;
        let mut item = zip.by_index(i).map_err(io_err)?;
        let rel = item.name().to_owned();
        if !item.is_file()
            || item.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000)
            || is_excluded_rel_path(&rel)
            || item.enclosed_name().is_none()
            || !names.insert(rel.to_lowercase())
            || !portable_name(&rel)
        {
            return Err(refused("This sync document contains unsafe or duplicate paths."));
        }
        total = total.saturating_add(item.size());
        if total > MAX_BYTES {
            return Err(refused("Google Drive sync is limited to 2 GiB."));
        }
        let path = stage.join(format!("drive-{i}.part"));
        let mut out = File::create(&path).map_err(io_err)?;
        let size = item.size();
        let mut digest = Sha256::new();
        let capture_id = relocation::page_path(&rel).is_some();
        page_prefix.clear();
        let mut seen = 0u64;
        loop {
            check_cancel(cancel)?;
            let n = item.read(&mut buffer).map_err(io_err)?;
            if n == 0 {
                break;
            }
            seen = seen.saturating_add(n as u64);
            if seen > size {
                return Err(invalid());
            }
            if capture_id {
                let remaining = relocation::NOTE_ID_PREFIX - page_prefix.len();
                page_prefix.extend_from_slice(&buffer[..n.min(remaining)]);
            }
            digest.update(&buffer[..n]);
            out.write_all(&buffer[..n]).map_err(io_err)?;
        }
        if seen != size {
            return Err(invalid());
        }
        let hash = format!("{:x}", digest.finalize());
        let note_id = if capture_id { relocation::note_id_from_prefix(&page_prefix, &rel) } else { None };
        remote.insert(rel, Entry { path, hash, size, note_id });
    }
    Ok(remote)
}

fn record(entry: &Entry, now: u64) -> ManifestEntry {
    ManifestEntry {
        local_sha256: entry.hash.clone(),
        local_size: entry.size,
        remote_id: 0,
        remote_fingerprint: entry.hash.clone(),
        synced_unix_secs: now,
    }
}

// Paths alone cannot identify a page. An old Drive copy must never donate
// its ink, files or subpages to a new page that reused the same folder.
// Look at Drive's current paths too, since another device may have moved a
// page whose only local copy is now in Deleted pages.
fn protected_pages(
    root: &Path,
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, Entry>,
    baseline: &BTreeMap<String, ManifestEntry>,
    moves: &relocation::Alignment,
    trash: &BTreeSet<String>,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<String>, SyncError> {
    let mut recycled = scan_recycled_items(root);
    let mut candidates = Vec::new();
    for (index, entry) in remote {
        check_cancel(cancel)?;
        let Some(dir) = relocation::page_path(index) else { continue };
        let occupied = || {
            refused(&format!("Different pages use {dir} on this device and in Drive. Move the local page to a different folder, then sync again."))
        };
        if let Some(here) = local.get(index) {
            if here.sha256 != entry.hash {
                let source = moves.sources.get(index).unwrap_or(index);
                if relocation::read_note_id(&local_path_for(root, source)?, source)? != entry.note_id {
                    return Err(occupied());
                }
            }
            continue;
        }
        let other = if index.ends_with("/index.md") { "index.html" } else { "index.md" };
        if local.contains_key(&format!("{dir}/{other}")) {
            return Err(occupied());
        }
        if (!recycled.is_empty() || !trash.is_empty()) && super::in_trash(index, trash).is_none() {
            candidates.push((format!("{dir}/"), index));
        }
    }

    // A move into another notebook followed by deleting that notebook can
    // leave the last shared copy under its old name. Only look inside Trash
    // when an otherwise downloadable page could be that copy. Include moves
    // followed by a page deletion, even when its notebook is also in Trash.
    if !trash.is_empty() && !candidates.is_empty() {
        for book in nocturne_store::notebook_trash::notebook_roots(root).map_err(|error| refused(&error.to_string()))? {
            check_cancel(cancel)?;
            let name = tree::folder_name(&book);
            if trash.contains(&name) {
                let roots = recycled.entry(name).or_default();
                if let Some(receipt) = book.parent() {
                    roots.extend(scan_recycled_items(receipt).into_values().flatten());
                }
                roots.push(book);
            }
        }
    }

    // Sort by directory, so a deleted parent protects its entire subtree.
    candidates.sort_unstable();
    let mut removed: Vec<String> = Vec::new();
    let mut moved_recycled_ids = None;
    for (prefix, index) in candidates {
        check_cancel(cancel)?;
        if removed.last().is_some_and(|parent| prefix.starts_with(parent)) {
            continue;
        }
        let Some(entry) = remote.get(index) else { continue };
        let receipt = if let Some(path) = matching_receipt(index, entry, &recycled) {
            path
        } else if let Some(id) = entry.note_id.as_deref() {
            // Either device may have moved this page since the last sync.
            let known_ids = match &mut moved_recycled_ids {
                Some(ids) => ids,
                slot @ None => slot.insert(recycled_ids_unique_on_drive(&recycled, remote, cancel)?),
            };
            let Some(&path) = known_ids.get(id) else { continue };
            path
        } else {
            continue;
        };
        let dir = prefix.trim_end_matches('/');
        if has_local_files(&prefix, local) {
            return Err(refused(&format!(
                "Local files occupy {dir} in Drive's copy of a deleted page. Move the local files to another folder, then sync again."
            )));
        }
        if !unchanged_subtree(&prefix, baseline, remote) {
            if trash.contains(receipt) {
                return Err(super::restore_before_sync(receipt));
            }
            return Err(refused(&format!(
                "The page at {dir} in Drive changed or moved. Restore {receipt} from Deleted pages on this device, then sync again."
            )));
        }
        removed.push(prefix);
    }
    // A recycled section or group owns its _node.toml and any sibling
    // files too. Restoring even one of them would occupy the restore path.
    for (dir, receipts) in recycled {
        check_cancel(cancel)?;
        let prefix = format!("{dir}/");
        if !trash.contains(&dir)
            && remote.contains_key(&format!("{prefix}_node.toml"))
            && receipts.iter().any(|receipt| std::fs::symlink_metadata(receipt.join("_node.toml")).is_ok_and(|info| info.is_file()))
        {
            // A new local section may reuse the path before the original
            // leaves Trash. Never blend the two by replacing Drive's metadata.
            if has_local_files(&prefix, local) {
                purge::guard_folder_reuse(root, &dir, local, remote)?;
                continue;
            }
            if !unchanged_subtree(&prefix, baseline, remote) {
                return Err(refused(&format!(
                    "The folder at {dir} in Drive changed. Restore {dir} from Deleted pages on this device, then sync again."
                )));
            }
            removed.push(prefix);
        }
    }
    Ok(removed)
}

fn has_local_files(prefix: &str, local: &BTreeMap<String, LocalEntry>) -> bool {
    local.range(prefix.to_owned()..).next().is_some_and(|(key, _)| key.starts_with(prefix))
}

fn unchanged_subtree(prefix: &str, baseline: &BTreeMap<String, ManifestEntry>, remote: &BTreeMap<String, Entry>) -> bool {
    let prior = baseline.range(prefix.to_owned()..).take_while(|(key, _)| key.starts_with(prefix));
    let current = remote.range(prefix.to_owned()..).take_while(|(key, _)| key.starts_with(prefix));
    prior.map(|(key, old)| (key, &old.remote_fingerprint)).eq(current.map(|(key, new)| (key, &new.hash)))
}

fn matching_receipt<'a>(index: &str, remote: &Entry, recycled: &'a BTreeMap<String, Vec<PathBuf>>) -> Option<&'a str> {
    // Match the exact page even when it was recycled with its section.
    index.match_indices('/').find_map(|(end, _)| {
        let (receipt, items) = recycled.get_key_value(&index[..end])?;
        items
            .iter()
            .any(|item| {
                let Some(file) = local_path_for(item, &index[end + 1..]).ok().filter(|file| file.is_file()) else { return false };
                match &remote.note_id {
                    Some(id) => relocation::read_note_id(&file, index).is_ok_and(|candidate| candidate.as_ref() == Some(id)),
                    None => sha256_file(&file).is_ok_and(|(hash, _)| hash == remote.hash),
                }
            })
            .then_some(receipt.as_str())
    })
}

// Match moved recycle entries by an unambiguous ID. Read only the page headers
// and do not descend into assets or links while looking for recycled subpages.
fn recycled_ids_unique_on_drive<'a>(
    recycled: &'a BTreeMap<String, Vec<PathBuf>>,
    remote: &BTreeMap<String, Entry>,
    cancel: Option<&AtomicBool>,
) -> Result<BTreeMap<String, &'a str>, SyncError> {
    let mut remote_ids = BTreeMap::new();
    for id in remote.values().filter_map(|entry| entry.note_id.as_deref()) {
        remote_ids.entry(id).and_modify(|unique| *unique = false).or_insert(true);
    }
    let mut recycled_ids = BTreeMap::new();
    let mut pending: Vec<_> = recycled.iter().flat_map(|(path, items)| items.iter().map(move |item| (item.clone(), path.as_str()))).collect();
    while let Some((dir, receipt)) = pending.pop() {
        check_cancel(cancel)?;
        if let Some((format, file)) = tree::page_file(&dir) {
            if !std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file()) {
                continue;
            }
            let index = format!("/{}", format.file_name());
            if let Ok(Some(id)) = relocation::read_note_id(&file, &index)
                && remote_ids.get(id.as_str()) == Some(&true)
            {
                recycled_ids.entry(id).and_modify(|path| *path = None).or_insert(Some(receipt));
            }
        } else if !std::fs::symlink_metadata(dir.join("_node.toml")).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())) {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with('.') && !name.eq_ignore_ascii_case("assets") {
                pending.push((entry.path(), receipt));
            }
        }
    }
    Ok(recycled_ids.into_iter().filter_map(|(id, path)| path.map(|path| (id, path))).collect())
}

/// Compare each page and asset to this device's last shared version. Stage
/// downloads separately and recheck open edits before they touch a notebook.
pub(super) fn stage_drive_sync(
    local_root: &Path,
    settings: &Settings,
    document: &dyn DriveDocument,
    expected_id: Option<&str>,
    cancel: Option<&AtomicBool>,
) -> Result<StagedSync, SyncError> {
    check_cancel(cancel)?;
    guard_pending_restores(local_root, cancel)?;
    let stage = SyncStage::acquire(local_root)?;
    let original = stage.dir.join("original.zip");
    document.read_into(&original)?;
    let (zip, id, mut history) = archive_header(&original)?;
    if expected_id.is_some_and(|expected| expected != id) {
        return Err(refused("This sync document has been replaced. Select the intended file again before syncing."));
    }
    let manifest_path = settings.path().with_file_name(format!("drive-{id}.json"));
    let target_key = make_target_key(local_root, "google-drive", 0, &id);
    let manifest = load_checkpoint(&manifest_path, &target_key)?;
    let mut baseline = manifest.entries;
    let mut revision = sha256_file(&original)?.0;
    if let Some(last) = baseline.remove(CHECKPOINT)
        && last.remote_fingerprint != revision
        && !history.contains(&last.remote_fingerprint)
    {
        return Err(refused(
            "This Drive copy is older or from a different edit history. Wait for Drive to update. If the copies stay different, keep both and create a fresh sync file.",
        ));
    }
    let mut remote = read_archive(zip, &stage.dir, cancel)?;
    let mut local = scan_local_tree(local_root, cancel)?;
    let now = unix_now_secs();
    let mut report = SyncReport { remote_path: "Google Drive".into(), ..SyncReport::default() };
    let mut downloads = Vec::new();
    let mut all: BTreeSet<_> = local.keys().chain(remote.keys()).chain(baseline.keys()).cloned().collect();
    validate_paths(local_root, &all)?;
    // Check whole notebooks before page relocation can rewrite any paths.
    // Unchanged remote copies stay in the shared ZIP for other devices.
    let trash = super::trashed_notebooks(local_root)?;
    if !trash.is_empty() {
        for rel in &all {
            if let Some(name) = super::in_trash(rel, &trash)
                && (local.contains_key(rel) || remote.get(rel).map(|r| &r.hash) != baseline.get(rel).map(|b| &b.remote_fingerprint))
            {
                return Err(super::restore_before_sync(name));
            }
        }
    }
    let recovered_moves = relocation::recover_completed(local_root, &local, &remote, &mut baseline, &manifest.page_ids, cancel)?;
    let moves = relocation::align(local_root, &mut local, &mut remote, &mut baseline, cancel)?;
    if recovered_moves || !moves.incoming.is_empty() || !moves.outgoing.is_empty() {
        all = local.keys().chain(remote.keys()).chain(baseline.keys()).cloned().collect();
        validate_paths(local_root, &all)?;
    }
    relocation::guard_node_kinds(local_root, &all, &local, &remote, &moves, cancel)?;
    let mut skipped = protected_pages(local_root, &local, &remote, &baseline, &moves, &trash, cancel)?;
    // Two libraries can independently create the same notebook or
    // section name. Never merge their children based on that name alone.
    for rel in remote.keys() {
        check_cancel(cancel)?;
        if let Some(dir) = rel.strip_suffix("/_node.toml")
            && local.contains_key(rel)
            && !dir.split('/').any(|part| part.eq_ignore_ascii_case("assets"))
        {
            purge::guard_folder_reuse(local_root, dir, &local, &remote)?;
        }
    }
    let mut omitted_folders = BTreeSet::new();
    for dir in manifest.omitted_folders {
        check_cancel(cancel)?;
        let prefix = format!("{dir}/");
        if has_local_files(&prefix, &local) {
            purge::guard_folder_reuse(local_root, &dir, &local, &remote)?;
        } else if remote.range(prefix.clone()..).next().is_some_and(|(key, _)| key.starts_with(&prefix))
            && unchanged_subtree(&prefix, &baseline, &remote)
        {
            // A changed shared copy or a new page in the same folder
            // supersedes the omission and is reconciled normally.
            skipped.push(prefix);
            omitted_folders.insert(dir);
        }
    }
    // Merge overlapping receipts, so a child prefix cannot obscure its
    // parent's later siblings during the binary search below.
    skipped.sort_unstable();
    skipped.dedup_by(|child, parent| child.starts_with(parent.as_str()));
    for rel in all {
        check_cancel(cancel)?;
        if !trash.is_empty() && super::in_trash(&rel, &trash).is_some() {
            continue;
        }
        let preceding = skipped.partition_point(|prefix| prefix.as_str() <= rel.as_str());
        if preceding > 0 && rel.starts_with(&skipped[preceding - 1]) {
            continue;
        }
        let here = local.get(&rel);
        let there = remote.get(&rel);
        let base = baseline.get(&rel);
        let same_here = here.zip(base).is_some_and(|(entry, b)| entry.sha256 == b.local_sha256);
        let same_there = there.zip(base).is_some_and(|(entry, b)| entry.hash == b.remote_fingerprint);
        match (here, there) {
            (None, None) => {
                baseline.remove(&rel);
            }
            (Some(l), Some(r)) if l.sha256 == r.hash => {
                baseline.insert(rel, record(r, now));
                report.unchanged += 1;
            }
            (Some(l), _) if there.is_none() || same_there => {
                let source = moves.sources.get(&rel).unwrap_or(&rel);
                let entry = Entry { path: local_path_for(local_root, source)?, hash: l.sha256.clone(), size: l.size, note_id: None };
                baseline.insert(rel.clone(), record(&entry, now));
                remote.insert(rel.clone(), entry);
                report.uploaded.push(rel);
            }
            (Some(_), None) => return Err(refused("The notebook changed while scanning. Try again.")),
            (_, Some(r)) => {
                // Concurrent edits go to a sibling file. Apply records the remote
                // revision so the following sync can publish the chosen local page.
                let conflict = here.is_some() && !same_here;
                downloads.push(StagedDownload {
                    rel_path: rel,
                    staged_file: r.path.clone(),
                    expected_local_sha256: if conflict { base.map(|b| b.local_sha256.clone()) } else { here.map(|l| l.sha256.clone()) },
                    downloaded_sha256: r.hash.clone(),
                    downloaded_size: r.size,
                    remote_id: 0,
                    remote_fingerprint: r.hash.clone(),
                    force_conflict_copy: conflict,
                });
            }
        }
    }
    let page_guards = relocation::guard_pages(local_root, &local, &remote, &moves, &downloads)?;
    report.moved_remote = moves.outgoing;
    if !report.uploaded.is_empty() || !report.moved_remote.is_empty() {
        let updated = stage.dir.join("updated.zip");
        history.insert(0, revision);
        write_archive(&updated, &id, &history, &mut remote, cancel)?;
        revision = sha256_file(&updated)?.0;
        check_cancel(cancel)?;
        guard_pending_restores(local_root, cancel)?;
        document.replace(&original, &updated)?;
    }
    baseline.insert(
        CHECKPOINT.into(),
        ManifestEntry { local_sha256: revision.clone(), local_size: 0, remote_id: 0, remote_fingerprint: revision, synced_unix_secs: now },
    );
    Ok(StagedSync {
        local_root: local_root.to_owned(),
        manifest_path,
        target_key,
        _stage: stage,
        manifest_entries: baseline,
        omitted_folders,
        manifest_page_ids: remote.into_iter().filter_map(|(rel, entry)| entry.note_id.filter(|id| id.len() <= 128).map(|id| (rel, id))).collect(),
        downloads,
        local_trashes: Vec::new(),
        page_guards,
        local_moves: moves.incoming,
        report,
        discovered_drive_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::apply_staged_sync;
    use super::*;
    use nocturne_store::testing::TempDir;
    use std::fs;

    fn device(t: &TempDir, name: &str) -> (PathBuf, Settings) {
        let home = t.path().join(name);
        let root = home.join("notebooks");
        fs::create_dir_all(root.join("physics")).expect("notebook");
        (root, Settings::at(home.join("settings.toml")))
    }

    fn sync(device: &(PathBuf, Settings), doc: &DriveFile) -> SyncReport {
        let stage = stage_drive_sync(&device.0, &device.1, doc, None, None).expect("stage");
        apply_staged_sync(stage, &device.1).expect("apply")
    }

    #[test]
    fn changes_travel_in_both_directions_and_conflicts_keep_both_versions() {
        let t = TempDir::new("drive-transfer");
        let a = device(&t, "a");
        let b = device(&t, "b");
        let doc = DriveFile::create(&t.path().join("Nocturne.zip"), &a.0).expect("create");
        let page = "physics/index.md";
        let ink = "physics/ink.svg";
        fs::write(a.0.join(page), "draft").expect("draft");
        fs::write(a.0.join(".private"), "never sync").expect("private");
        assert_eq!(sync(&a, &doc).uploaded, [page]);
        assert_eq!(sync(&b, &doc).downloaded, [page]);
        assert!(!b.0.join(".private").exists());
        fs::write(b.0.join(ink), "<svg/>").expect("ink");
        fs::write(b.0.join(page), "remote").expect("page");
        sync(&b, &doc);
        fs::write(a.0.join(page), "local").expect("local");
        let report = sync(&a, &doc);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(fs::read_to_string(a.0.join(page)).expect("local"), "local");
        assert_eq!(fs::read_to_string(a.0.join(&report.conflicts[0])).expect("conflict"), "remote");
        assert_eq!(fs::read_to_string(a.0.join(ink)).expect("drawing"), "<svg/>");
        assert!(sync(&a, &doc).conflicts.is_empty());
        assert!(sync(&b, &doc).conflicts.is_empty());
        assert_eq!(fs::read_to_string(b.0.join(page)).expect("page"), "local");
    }

    #[test]
    fn mid_sync_edits_and_remote_changes_are_preserved() {
        let t = TempDir::new("drive-races");
        let a = device(&t, "a");
        let b = device(&t, "b");
        let archive = t.path().join("Nocturne.zip");
        let doc = DriveFile::create(&archive, &a.0).expect("create");
        let note = "physics/index.md";
        fs::write(a.0.join(note), "original").expect("page");
        sync(&a, &doc);
        sync(&b, &doc);
        let original = t.path().join("copy.zip");
        doc.read_into(&original).expect("copy");
        fs::write(a.0.join(note), "from a").expect("page");
        sync(&a, &doc);
        assert!(matches!(doc.replace(&original, &original), Err(SyncError::SafetyRefused(_))));
        let staged = stage_drive_sync(&b.0, &b.1, &doc, None, None).expect("stage");
        fs::write(b.0.join(note), "still typing").expect("last local edit");
        let report = apply_staged_sync(staged, &b.1).expect("apply");
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(fs::read_to_string(b.0.join(note)).expect("page"), "still typing");
        assert_eq!(fs::read_to_string(b.0.join(&report.conflicts[0])).expect("conflict"), "from a");
    }

    #[test]
    fn old_or_replaced_drive_documents_cannot_roll_notes_back() {
        let t = TempDir::new("drive-checkpoint");
        let a = device(&t, "a");
        let path = t.path().join("Nocturne.zip");
        let doc = DriveFile::create(&path, &a.0).expect("document");
        let page = a.0.join("physics/page.md");
        fs::write(&page, "version 1").expect("first");
        sync(&a, &doc);
        let old = fs::read(&path).expect("old");
        fs::write(&page, "version 2").expect("second");
        sync(&a, &doc);
        fs::write(&path, old).expect("simulate stale provider");
        assert!(matches!(stage_drive_sync(&a.0, &a.1, &doc, None, None), Err(SyncError::SafetyRefused(_))));
        assert_eq!(fs::read_to_string(&page).expect("local"), "version 2");
        assert!(matches!(stage_drive_sync(&a.0, &a.1, &doc, Some("another-id"), None), Err(SyncError::SafetyRefused(_))));
    }

    #[test]
    fn equivalent_ancestor_folders_cannot_merge_on_another_device() {
        let t = TempDir::new("drive-folders");
        let (root, _) = device(&t, "a");
        for (one, two) in [("Physics/A/x.md", "Physics/a/y.md"), ("Å/a.md", "A\u{30a}/b.md"), ("p/q", "p/q/d")] {
            assert!(validate_paths(&root, &BTreeSet::from([one.to_owned(), two.to_owned()])).is_err());
        }
    }

    #[test]
    fn cancellation_and_cross_platform_name_collisions_keep_the_original() {
        let t = TempDir::new("drive-cancel");
        let (root, settings) = device(&t, "a");
        let path = t.path().join("Nocturne.zip");
        let doc = DriveFile::create(&path, &root).expect("document");
        let cancelled = AtomicBool::new(true);
        assert!(matches!(stage_drive_sync(&root, &settings, &doc, None, Some(&cancelled)), Err(SyncError::Cancelled)));
        assert!(!portable_name("p/nul.md"));
        assert!(!portable_name("p/photo."));
        let mut zip = ZipWriter::new(File::create(&path).expect("zip"));
        zip.set_comment(format!("{FORMAT}{}", new_id()));
        for name in ["physics/Note.md", "physics/note.md"] {
            zip.start_file(name, SimpleFileOptions::default()).expect("entry");
            zip.write_all(b"hello").expect("data");
        }
        zip.finish().expect("finish");
        let before = fs::read(&path).expect("archive");
        assert!(matches!(stage_drive_sync(&root, &settings, &doc, None, None), Err(SyncError::SafetyRefused(_))));
        assert_eq!(fs::read(&path).expect("archive"), before);
        assert!(!root.join("physics/note.md").exists());
    }

    #[test]
    fn separate_libraries_respect_the_same_write_lock() {
        let t = TempDir::new("drive-write-lock");
        let (root, _) = device(&t, "a");
        let (other, _) = device(&t, "b");
        let path = t.path().join("notes.zip");
        let doc = DriveFile::create(&path, &root).expect("document");
        let second = DriveFile::open(&path, &other).expect("other");
        let original = t.path().join("original.zip");
        doc.read_into(&original).expect("snapshot");
        let replacement = t.path().join("replacement.zip");
        create_drive_document(&replacement).expect("replacement");
        let _lock = super::super::lock_sync_file(&doc.lock_path()).expect("writer lock");
        assert!(matches!(second.replace(&original, &replacement), Err(SyncError::SafetyRefused(_))));
        assert_eq!(fs::read(&path).expect("remote"), fs::read(&original).expect("original"));
    }

    #[test]
    fn refuses_ordinary_files_path_traversal_and_recursive_sync() {
        let t = TempDir::new("drive-invalid");
        let (root, settings) = device(&t, "a");
        let path = t.path().join("unrelated.zip");
        fs::write(&path, b"personal").expect("file");
        assert!(DriveFile::create(&path, &root).is_err());
        let doc = DriveFile::open(&path, &root).expect("select");
        assert!(stage_drive_sync(&root, &settings, &doc, None, None).is_err());
        assert_eq!(fs::read(&path).expect("original"), b"personal");
        assert!(DriveFile::create(&root.join("bad.zip"), &root).is_err());
        let mut zip = ZipWriter::new(File::create(&path).expect("zip"));
        zip.set_comment(format!("{FORMAT}{}", new_id()));
        zip.start_file("../outside", SimpleFileOptions::default()).expect("entry");
        zip.write_all(b"no").expect("payload");
        zip.finish().expect("finish");
        assert!(matches!(stage_drive_sync(&root, &settings, &doc, None, None), Err(SyncError::SafetyRefused(_))));
        assert!(inspect_drive_document(&root, path.to_str().expect("path")).is_err());
        assert!(!root.parent().expect("parent").join("outside").exists());
    }
}
