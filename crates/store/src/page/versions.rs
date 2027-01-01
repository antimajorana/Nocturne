//! Bounded, immutable checkpoints of a page and its editable handwriting.
//!
//! Ordinary saves take a pre-change checkpoint at most every five minutes. Changing
//! the set of ink files also takes a checkpoint, so creating or removing a drawing
//! does not hide it behind a recent text save. Restores always preserve the current
//! state first. Assets are intentionally outside this first version of history.

use super::fs;
use super::{MAX_PAGE_BYTES, Page, body_of, check_page_size, read_direction, sync_directory, with_id, write_atomic_file, write_new_file};
use crate::error::{Result, StoreError};
use crate::tree::{UNTITLED_PAGE, page_file, raw_title, read_node};
use nocturne_model::{PageFormat, id::new_id, kv, time::iso_now};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

const MAX_VERSIONS: usize = 50;
const MAX_VERSION_BYTES: u64 = 128 * 1024 * 1024;
const MAX_INK_FILES: usize = 64;
const MAX_MANIFEST_BYTES: u64 = 32 * 1024;
const VERSION_INTERVAL_NS: u128 = 5 * 60 * 1_000_000_000;
static PAGE_WRITER: Mutex<()> = Mutex::new(());

/// A checkpoint, newest first. `bytes` includes the page file and captured ink.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub id: String,
    pub created: String,
    pub bytes: u64,
}

/// A read-only checkpoint preview. Assets continue to refer to the current page's
/// assets folder; they are not included in this phase of history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionPreview {
    pub page: Page,
    /// Explicit colour at the checkpoint, before applying any device preference.
    pub page_colour: Option<nocturne_model::PaperColor>,
    /// Original file names and SVG text, in file-name order.
    pub ink: Vec<(String, String)>,
    /// False for older, page-file-only checkpoints. Restoring those leaves ink alone.
    pub includes_ink: bool,
}

struct SavedFile {
    bytes: Vec<u8>,
    #[cfg(not(target_arch = "wasm32"))]
    permissions: fs::Permissions,
}

impl SavedFile {
    fn permissions(&self) -> Option<fs::Permissions> {
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Some(self.permissions.clone())
        }
    }
}

struct State {
    format: PageFormat,
    page: SavedFile,
    ink: BTreeMap<String, SavedFile>,
    includes_ink: bool,
}

struct Manifest {
    version: Version,
    format: PageFormat,
    ink: Vec<String>,
    includes_ink: bool,
}

pub(super) fn lock() -> Result<MutexGuard<'static, ()>> {
    PAGE_WRITER.lock().map_err(|_| StoreError::invalid("the page writer stopped unexpectedly; reopen the notebook before saving"))
}

/// Lists only fully published checkpoints. No file is changed by this function.
pub fn versions(dir: &Path) -> Result<Vec<Version>> {
    let _guard = lock()?;
    let (format, _) = require_page(dir)?;
    Ok(manifests(dir, format)?.into_iter().map(|m| m.version).collect())
}

/// Reads the selected checkpoint without changing the page, its ink or its history.
/// Malformed, incomplete, oversized and symlinked snapshots are refused.
pub fn version_preview(dir: &Path, id: &str) -> Result<VersionPreview> {
    let _guard = lock()?;
    let (format, _) = require_page(dir)?;
    let state = read_snapshot(dir, id, format)?;
    let text = std::str::from_utf8(&state.page.bytes).map_err(|_| StoreError::invalid("the saved page is not UTF-8 text"))?;
    let title = raw_title(format, text);
    let page = Page {
        format,
        title: title.clone().unwrap_or_else(|| UNTITLED_PAGE.to_string()),
        has_title: title.is_some(),
        body: body_of(format, text),
        dir: read_direction(text, format),
    };
    let ink = state
        .ink
        .into_iter()
        .map(|(name, file)| String::from_utf8(file.bytes).map(|svg| (name, svg)).map_err(|_| StoreError::invalid("the saved ink is not UTF-8 text")))
        .collect::<Result<Vec<_>>>()?;
    let page_colour = super::appearance_from_text(format, text).1.as_deref().and_then(nocturne_model::PaperColor::parse);
    Ok(VersionPreview { page, page_colour, ink, includes_ink: state.includes_ink })
}

/// Restores text and, for new checkpoints, the exact captured set of ink files.
/// A durable pre-restore checkpoint and rollback journal precede every replacement.
/// On failure the original state is restored; if rollback itself fails, opening or
/// saving the page retries it from the journal before doing any other work.
pub fn restore_version(dir: &Path, id: &str) -> Result<()> {
    let _guard = lock()?;
    recover_restore(dir)?;
    let (format, _) = require_page(dir)?;
    let mut target = read_snapshot(dir, id, format)?;
    let text = std::str::from_utf8(&target.page.bytes).map_err(|_| StoreError::invalid("the saved page is not UTF-8 text"))?;
    let text = match read_node(dir).filter(|node| !node.id.is_empty()) {
        Some(current) => with_id(format, text, &current.id),
        None => text.to_string(),
    };
    check_page_size(&text)?;
    target.page.bytes = text.into_bytes();
    let current = current_state(dir)?;
    // Clear any retention overflow left by an earlier cleanup failure before
    // allocating another checkpoint. The selected target is already in memory.
    prune(dir, format)?;
    // Do not prune yet: the selected target and rollback copy must both survive
    // until the journal is removed, even when retention is already at its limit.
    let backup = publish(dir, &current)?;
    let journal = journal_path(dir);
    let record = format!("backup = {}\n", kv::quote(&backup));
    // The journal rename may have succeeded even if flushing its directory
    // failed. Keep its referenced checkpoint on every error path: removing or
    // pruning it here could leave a durable journal without a rollback copy.
    write_atomic_file(&journal, &record)?;
    let applied = apply_state(dir, &target);
    match applied {
        Ok(()) => {
            // Removing the journal is the commit point. If that fails, leave it
            // intact so retrying the page recovers the original state.
            if let Err(error) = fs::remove_file(&journal) {
                let _ = apply_state(dir, &current);
                return Err(StoreError::io("commit restored page", &journal, error));
            }
            sync_directory(&dir.join(".nocturne"))?;
            prune(dir, format)
        }
        Err(error) => {
            if let Err(rollback) = apply_state(dir, &current) {
                return Err(StoreError::invalid(format!(
                    "{error}; the previous page remains in version {backup}; recovery will retry when this page opens: {rollback}"
                )));
            }
            fs::remove_file(&journal).map_err(|e| StoreError::io("finish page recovery", &journal, e))?;
            sync_directory(&dir.join(".nocturne"))?;
            prune(dir, format)?;
            Err(error)
        }
    }
}

/// Removes editable ink through the same checkpoint boundary used by ink saves.
/// Missing files are already removed. A drawing outside a page may be removed
/// without history. Unsupported ink.svg content requires a byte-identical backup.
pub fn remove_ink_file(path: &Path) -> Result<()> {
    let _guard = lock()?;
    let dir = path.parent().ok_or_else(|| StoreError::invalid("the ink file has no page folder"))?;
    let is_page = page_file(dir).is_some();
    if is_page {
        recover_restore(dir)?;
    }
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(StoreError::io("read", path, e)),
        Ok(meta) if !meta.is_file() => return Err(StoreError::invalid("the ink file is not a regular file")),
        Ok(_) => {}
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if is_conflict_copy_name(name) {
        return Err(StoreError::invalid("sync conflict copies must be kept for review"));
    }
    if !is_ink_write(path, "")? && !(name == "ink.svg" && original_was_preserved(path)?) {
        return Err(StoreError::invalid("only editable ink, or original ink already preserved in a matching backup, can be removed"));
    }
    if is_page {
        snapshot_current(dir, true)?;
    }
    fs::remove_file(path).map_err(|e| StoreError::io("remove ink", path, e))?;
    sync_directory(dir)
}

pub(super) fn is_ink_write(path: &Path, text: &str) -> Result<bool> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if !name.to_ascii_lowercase().ends_with(".svg") || is_conflict_copy_name(name) {
        return Ok(false);
    }
    let existing = match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return Err(StoreError::invalid("the ink file is not a regular file")),
        Ok(_) => nocturne_ink::svg::is_ink(&super::read_head(path, 4096).map_err(|e| StoreError::io("read", path, e))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(StoreError::io("read", path, e)),
    };
    Ok(existing || nocturne_ink::svg::is_ink(text))
}

pub(super) fn check_page_write(dir: &Path, text: &str) -> Result<()> {
    check_page_size(text)?;
    let mut bytes = text.len() as u64;
    for name in ink_names(dir)? {
        bytes = bytes.saturating_add(regular_metadata(&dir.join(name))?.len());
    }
    if bytes > MAX_VERSION_BYTES {
        return Err(StoreError::invalid("this page would exceed the page history size limit"));
    }
    Ok(())
}

/// Refuse a save that would exceed the next checkpoint's limits before changing
/// the page. A successful ink save must remain recoverable on its next edit.
pub(super) fn check_ink_write(dir: &Path, path: &Path, text: &str) -> Result<()> {
    check_page_size(text)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|name| safe_ink_name(name))
        .ok_or_else(|| StoreError::invalid("the ink file name is not safe to checkpoint"))?;
    let (_, page) = require_page(dir)?;
    let names = ink_names(dir)?;
    let mut bytes = regular_metadata(&page)?.len().saturating_add(text.len() as u64);
    for other in names.iter().filter(|other| other.as_str() != name) {
        bytes = bytes.saturating_add(regular_metadata(&dir.join(other))?.len());
    }
    let files = names.len() + usize::from(!names.iter().any(|other| other == name));
    if bytes > MAX_VERSION_BYTES || files > MAX_INK_FILES {
        return Err(StoreError::invalid("this drawing would exceed the page history size limit"));
    }
    Ok(())
}

pub(super) fn snapshot_current(dir: &Path, force: bool) -> Result<()> {
    let (format, _) = require_page(dir)?;
    prune(dir, format)?;
    let existing = manifests(dir, format)?;
    if !force && let Some(last) = existing.first() {
        let now_id = new_id();
        let recent = id_time(&last.version.id).zip(id_time(&now_id)).is_some_and(|(before, now)| now.saturating_sub(before) < VERSION_INTERVAL_NS);
        let same_files = last.includes_ink && ink_names(dir)? == last.ink;
        if recent && same_files {
            return Ok(());
        }
    }
    let state = current_state(dir)?;
    if let Some(last) = existing.first() {
        let previous = read_snapshot(dir, &last.version.id, state.format)?;
        if same_state(&state, &previous) {
            return prune(dir, state.format);
        }
    }
    publish(dir, &state)?;
    prune(dir, state.format)
}

/// Called under the writer lock by load/save/restore. Recovery does not depend on
/// metadata timestamps and does not change any file's recorded modification time.
pub(super) fn recover_restore(dir: &Path) -> Result<()> {
    // Reading a page needs the versions folder only when a journal actually
    // calls for a rollback. A damaged history must still block writes, but it
    // should not prevent opening the original after a failed move.
    let metadata = dir.join(".nocturne");
    match fs::symlink_metadata(&metadata) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(StoreError::io("read", &metadata, e)),
        Ok(meta) if meta.is_file() => return Ok(()),
        Ok(meta) if !meta.is_dir() => return Err(StoreError::invalid(format!("{} is not a regular folder", metadata.display()))),
        Ok(_) => {}
    }
    let journal = journal_path(dir);
    let text = match fs::symlink_metadata(&journal) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(StoreError::io("read recovery journal", &journal, e)),
        Ok(_) => read_text(&journal, MAX_MANIFEST_BYTES)?,
    };
    let values = kv::parse(&text);
    let id = values.get("backup").ok_or_else(|| StoreError::invalid("the page recovery journal is incomplete"))?;
    let (format, _) = require_page(dir)?;
    let state = read_snapshot(dir, id, format)?;
    apply_state(dir, &state)?;
    fs::remove_file(&journal).map_err(|e| StoreError::io("finish page recovery", &journal, e))?;
    sync_directory(&dir.join(".nocturne"))?;
    prune(dir, format)
}

pub(super) fn version_dir(dir: &Path) -> PathBuf {
    dir.join(".nocturne").join("versions")
}

fn journal_path(dir: &Path) -> PathBuf {
    dir.join(".nocturne").join("restore.toml")
}

fn require_page(dir: &Path) -> Result<(PageFormat, PathBuf)> {
    page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))
}

fn id_time(id: &str) -> Option<u128> {
    id.get(..16).and_then(|value| u128::from_str_radix(value, 16).ok())
}

fn valid_version_id(id: &str) -> bool {
    id.len() == 20 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The exact timestamp/suffix shape written by sync. Ordinary user file names
/// containing the word "conflict" do not become hidden handwriting by accident.
pub(super) fn is_conflict_copy_name(name: &str) -> bool {
    let Some((stem, tail)) = name.rsplit_once(".conflict-") else { return false };
    if stem.is_empty() {
        return false;
    }
    let tag = tail.rsplit_once('.').map_or(tail, |(tag, _)| tag);
    let mut parts = tag.split('-');
    let number = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    if !parts.next().is_some_and(number) {
        return false;
    }
    if let Some(suffix) = parts.next()
        && !number(suffix)
    {
        return false;
    }
    parts.next().is_none()
}

/// The pen preserves unsupported original content before it removes/replaces
/// ink.svg. Accept removal only when that exact content is still in a regular
/// sibling backup; a plain picture called ink.svg cannot be silently discarded.
fn original_was_preserved(path: &Path) -> Result<bool> {
    let Some(dir) = path.parent() else { return Ok(false) };
    let original = read_file(path, MAX_VERSION_BYTES)?;
    let entries = fs::read_dir(dir).map_err(|e| StoreError::io("read", dir, e))?;
    let mut compared = 0u64;
    for (count, entry) in entries.enumerate() {
        if count >= 10_000 {
            return Err(StoreError::invalid("there are too many ink backups to inspect safely"));
        }
        let entry = entry.map_err(|e| StoreError::io("read", dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let backup = name == "ink.svg.bak"
            || name
                .strip_prefix("ink-")
                .and_then(|name| name.strip_suffix(".svg.bak"))
                .is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
        if !backup {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| StoreError::io("read", &entry.path(), e))?;
        if !meta.is_file() || meta.len() != original.bytes.len() as u64 {
            continue;
        }
        compared = compared.saturating_add(meta.len());
        if compared > MAX_VERSION_BYTES {
            return Err(StoreError::invalid("the ink backups are too large to inspect safely"));
        }
        if read_file(&entry.path(), MAX_VERSION_BYTES)?.bytes == original.bytes {
            return Ok(true);
        }
    }
    Ok(false)
}

fn safe_ink_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !is_conflict_copy_name(name)
        && !name.contains(['/', '\\', ':', '\n', '\r'])
        && name.to_ascii_lowercase().ends_with(".svg")
}

fn regular_metadata(path: &Path) -> Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path).map_err(|e| StoreError::io("read", path, e))?;
    if !meta.is_file() {
        return Err(StoreError::invalid(format!("{} is not a regular file", path.display())));
    }
    Ok(meta)
}

fn read_file(path: &Path, limit: u64) -> Result<SavedFile> {
    let meta = regular_metadata(path)?;
    if meta.len() > limit {
        return Err(StoreError::invalid("this page checkpoint is too large"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| StoreError::io("read", path, e))?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| StoreError::io("read", path, e))?;
    if bytes.len() as u64 > limit {
        return Err(StoreError::invalid("this page checkpoint is too large"));
    }
    Ok(SavedFile {
        bytes,
        #[cfg(not(target_arch = "wasm32"))]
        permissions: meta.permissions(),
    })
}

fn read_text(path: &Path, limit: u64) -> Result<String> {
    String::from_utf8(read_file(path, limit)?.bytes).map_err(|_| StoreError::invalid("this page checkpoint is not UTF-8 text"))
}

fn checked_directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|e| StoreError::io("read", path, e))?;
    if !meta.is_dir() {
        return Err(StoreError::invalid(format!("{} is not a regular folder", path.display())));
    }
    Ok(())
}

fn history_directory(dir: &Path, create: bool) -> Result<bool> {
    for path in [dir.join(".nocturne"), version_dir(dir)] {
        match fs::symlink_metadata(&path) {
            Ok(_) => checked_directory(&path)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !create => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::create_dir(&path).map_err(|e| StoreError::io("create", &path, e))?,
            Err(e) => return Err(StoreError::io("read", &path, e)),
        }
    }
    Ok(true)
}

fn ink_names(dir: &Path) -> Result<Vec<String>> {
    let entries = fs::read_dir(dir).map_err(|e| StoreError::io("read", dir, e))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| StoreError::io("read", dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !safe_ink_name(&name) {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| StoreError::io("read", &entry.path(), e))?;
        if !meta.is_file() {
            if name == "ink.svg" {
                return Err(StoreError::invalid("ink.svg is not a regular file"));
            }
            continue;
        }
        let head = super::read_head(&entry.path(), 4096).map_err(|e| StoreError::io("read", &entry.path(), e))?;
        if nocturne_ink::svg::is_ink(&head) {
            names.push(name);
            if names.len() > MAX_INK_FILES {
                return Err(StoreError::invalid("this page has too many ink files to checkpoint safely"));
            }
        }
    }
    names.sort();
    Ok(names)
}

fn current_state(dir: &Path) -> Result<State> {
    let (format, path) = require_page(dir)?;
    let page = read_file(&path, MAX_PAGE_BYTES as u64)?;
    let mut ink = BTreeMap::new();
    let mut total = page.bytes.len() as u64;
    for name in ink_names(dir)? {
        let file = read_file(&dir.join(&name), (MAX_PAGE_BYTES as u64).min(MAX_VERSION_BYTES.saturating_sub(total)))?;
        total += file.bytes.len() as u64;
        ink.insert(name, file);
    }
    Ok(State { format, page, ink, includes_ink: true })
}

fn read_manifest(dir: &Path, id: &str, format: PageFormat) -> Result<Manifest> {
    if !valid_version_id(id) {
        return Err(StoreError::invalid("that page version id is not valid"));
    }
    if !history_directory(dir, false)? {
        return Err(StoreError::NotFound(format!("page version {id}")));
    }
    let entry = version_dir(dir).join(id);
    checked_directory(&entry)?;
    let values = kv::parse(&read_text(&entry.join("version.toml"), MAX_MANIFEST_BYTES)?);
    if values.get("id").map(String::as_str) != Some(id) {
        return Err(StoreError::invalid("the page checkpoint manifest has a different id"));
    }
    let includes_ink = match values.get("schema").map(String::as_str) {
        None => false,
        Some("2") => true,
        _ => return Err(StoreError::invalid("the page checkpoint uses an unsupported format")),
    };
    let mut ink = Vec::new();
    if includes_ink {
        if values.get("page").map(String::as_str) != Some(format.file_name()) {
            return Err(StoreError::invalid("the page checkpoint has a different page format"));
        }
        let count = values
            .get("ink_count")
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n <= MAX_INK_FILES)
            .ok_or_else(|| StoreError::invalid("the page checkpoint has an invalid ink list"))?;
        for index in 0..count {
            let name = values
                .get(&format!("ink_{index}"))
                .filter(|name| safe_ink_name(name))
                .cloned()
                .ok_or_else(|| StoreError::invalid("the page checkpoint has an unsafe ink file name"))?;
            if ink.contains(&name) {
                return Err(StoreError::invalid("the page checkpoint lists an ink file twice"));
            }
            ink.push(name);
        }
    }
    let mut bytes = regular_metadata(&entry.join(format.file_name()))?.len();
    if bytes > MAX_PAGE_BYTES as u64 {
        return Err(StoreError::invalid("this saved page is too large to open"));
    }
    for name in &ink {
        let size = regular_metadata(&entry.join(name))?.len();
        if size > MAX_PAGE_BYTES as u64 {
            return Err(StoreError::invalid("this saved drawing is too large to open"));
        }
        bytes = bytes.saturating_add(size);
    }
    if bytes > MAX_VERSION_BYTES {
        return Err(StoreError::invalid("this page checkpoint is too large"));
    }
    Ok(Manifest {
        version: Version { id: id.to_string(), created: values.get("created").cloned().unwrap_or_default(), bytes },
        format,
        ink,
        includes_ink,
    })
}

fn manifests(dir: &Path, format: PageFormat) -> Result<Vec<Manifest>> {
    if !history_directory(dir, false)? {
        return Ok(Vec::new());
    }
    let root = version_dir(dir);
    let entries = fs::read_dir(&root).map_err(|e| StoreError::io("read", &root, e))?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| StoreError::io("read", &root, e))?;
        let id = entry.file_name().to_string_lossy().into_owned();
        if valid_version_id(&id) {
            match read_manifest(dir, &id, format) {
                Ok(manifest) => found.push(manifest),
                // An interrupted/manual copy is not a recoverable checkpoint. It
                // must never throttle a new checkpoint or be restored as one.
                Err(error) => log::warn!("Ignoring invalid page checkpoint {}: {error}", entry.path().display()),
            }
        }
    }
    found.sort_by(|a, b| b.version.id.cmp(&a.version.id));
    Ok(found)
}

fn read_snapshot(dir: &Path, id: &str, format: PageFormat) -> Result<State> {
    let manifest = read_manifest(dir, id, format)?;
    let entry = version_dir(dir).join(id);
    let page = read_file(&entry.join(manifest.format.file_name()), MAX_PAGE_BYTES as u64)?;
    // Validate the text before any current files can be changed.
    std::str::from_utf8(&page.bytes).map_err(|_| StoreError::invalid("the saved page is not UTF-8 text"))?;
    let mut ink = BTreeMap::new();
    for name in manifest.ink {
        let file = read_file(&entry.join(&name), MAX_PAGE_BYTES as u64)?;
        let text = std::str::from_utf8(&file.bytes).map_err(|_| StoreError::invalid("the saved ink is not UTF-8 text"))?;
        if !nocturne_ink::svg::is_ink(text) {
            return Err(StoreError::invalid("the saved drawing has no editable ink namespace"));
        }
        ink.insert(name, file);
    }
    Ok(State { format, page, ink, includes_ink: manifest.includes_ink })
}

fn same_state(a: &State, b: &State) -> bool {
    a.includes_ink == b.includes_ink
        && a.page.bytes == b.page.bytes
        && a.ink.len() == b.ink.len()
        && a.ink.iter().all(|(name, file)| b.ink.get(name).is_some_and(|other| file.bytes == other.bytes))
}

fn publish(dir: &Path, state: &State) -> Result<String> {
    history_directory(dir, true)?;
    let root = version_dir(dir);
    // A previous process may have stopped before publishing a checkpoint. Only
    // our reserved staging names are removed, never unknown files or folders.
    for entry in fs::read_dir(&root).map_err(|e| StoreError::io("read", &root, e))? {
        let entry = entry.map_err(|e| StoreError::io("read", &root, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.strip_prefix(".pending-").is_some_and(valid_version_id) {
            checked_directory(&entry.path())?;
            fs::remove_dir_all(entry.path()).map_err(|e| StoreError::io("remove unfinished checkpoint", &entry.path(), e))?;
        }
    }
    let id = new_id();
    // The browser host persists a whole synchronous edit together and can
    // rename individual files only. Write the manifest last in both cases.
    #[cfg(target_arch = "wasm32")]
    let pending = root.join(&id);
    #[cfg(not(target_arch = "wasm32"))]
    let pending = root.join(format!(".pending-{id}"));
    fs::create_dir(&pending).map_err(|e| StoreError::io("create", &pending, e))?;
    let result = (|| -> Result<()> {
        write_new_file(&pending.join(state.format.file_name()), &state.page.bytes, state.page.permissions())?;
        let mut info = format!(
            "schema = \"2\"\nid = {}\ncreated = {}\npage = {}\nink_count = {}\n",
            kv::quote(&id),
            kv::quote(&iso_now()),
            kv::quote(state.format.file_name()),
            state.ink.len()
        );
        for (index, (name, file)) in state.ink.iter().enumerate() {
            write_new_file(&pending.join(name), &file.bytes, file.permissions())?;
            info.push_str(&format!("ink_{index} = {}\n", kv::quote(name)));
        }
        write_new_file(&pending.join("version.toml"), info.as_bytes(), None)?;
        sync_directory(&pending)?;
        #[cfg(not(target_arch = "wasm32"))]
        fs::rename(&pending, root.join(&id)).map_err(|e| StoreError::io("publish checkpoint", &pending, e))?;
        sync_directory(&root)?;
        sync_directory(&dir.join(".nocturne"))?;
        sync_directory(dir)
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&pending);
        return Err(error);
    }
    Ok(id)
}

fn prune(dir: &Path, format: PageFormat) -> Result<()> {
    let existing = manifests(dir, format)?;
    let mut bytes = 0u64;
    for (index, manifest) in existing.into_iter().enumerate() {
        bytes = bytes.saturating_add(manifest.version.bytes);
        if index >= MAX_VERSIONS || bytes > MAX_VERSION_BYTES {
            let entry = version_dir(dir).join(&manifest.version.id);
            fs::remove_dir_all(&entry).map_err(|e| StoreError::io("remove old checkpoint", &entry, e))?;
        }
    }
    Ok(())
}

fn apply_state(dir: &Path, state: &State) -> Result<()> {
    // Refuse to overwrite a newly arrived ordinary picture or a symlink with
    // historical ink. All destinations are checked before the first replacement.
    let current_ink = if state.includes_ink { ink_names(dir)? } else { Vec::new() };
    for name in state.ink.keys() {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() || !current_ink.contains(name) => {
                return Err(StoreError::invalid(format!("restoring ink would overwrite another file: {}", path.display())));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(StoreError::io("read", &path, e)),
        }
    }
    for (name, file) in &state.ink {
        let text = std::str::from_utf8(&file.bytes).map_err(|_| StoreError::invalid("the saved ink is not UTF-8 text"))?;
        write_atomic_file(&dir.join(name), text)?;
    }
    for name in current_ink {
        if !state.ink.contains_key(&name) {
            let path = dir.join(name);
            fs::remove_file(&path).map_err(|e| StoreError::io("remove ink", &path, e))?;
        }
    }
    let text = std::str::from_utf8(&state.page.bytes).map_err(|_| StoreError::invalid("the saved page is not UTF-8 text"))?;
    write_atomic_file(&dir.join(state.format.file_name()), text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ops, settings::Settings, testing::TempDir};
    use nocturne_model::NodeKind;

    fn setup(label: &str, format: PageFormat) -> (TempDir, PathBuf) {
        let temp = TempDir::new(label);
        let settings = Settings::at(temp.path().join("settings.toml"));
        let notebook = ops::create_notebook(temp.path(), "Notebook", None, &settings).expect("notebook");
        let page = ops::create_node(&notebook, "Page", NodeKind::Page, Some(format), &settings).expect("page");
        (temp, page)
    }

    fn ink(label: &str) -> String {
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"https://nocturne.org/ns/ink\"><title>{label}</title></svg>")
    }

    #[test]
    fn version_preview_reads_paper_from_the_checkpoint_not_the_live_page() {
        for format in PageFormat::ALL {
            let (_tmp, page) = setup("version-paper", format);
            super::super::set_appearance(&page, None, Some("#AB1234")).expect("set paper");
            super::super::write_atomic(&page.join("ink.svg"), &ink("first")).expect("checkpoint");
            super::super::write_atomic(&page.join("ink-2.svg"), &ink("second")).expect("checkpoint with paper and ink");
            let id = versions(&page).expect("versions")[0].id.clone();
            super::super::set_appearance(&page, None, None).expect("clear paper");
            let preview = version_preview(&page, &id).expect("snapshot paper");
            assert_eq!(preview.page_colour, Some(nocturne_model::PaperColor::Rgb(171, 18, 52)));
            assert_eq!(super::super::appearance(&page).expect("live paper").1, None);
        }
    }

    #[test]
    fn ink_only_saves_checkpoint_the_drawing_and_preview_changes_nothing() {
        for format in PageFormat::ALL {
            let (_temp, page) = setup("version-ink-only", format);
            let first = ink("first");
            super::super::write_atomic(&page.join("ink.svg"), &first).expect("first drawing");
            let second = ink("second");
            super::super::write_atomic(&page.join("ink.svg"), &second).expect("second drawing");
            let entries = versions(&page).expect("versions");
            assert_eq!(entries.len(), 2, "ink appears even after a recent text checkpoint");
            let before = fs::read(page.join(format.file_name())).expect("page text");
            let preview = version_preview(&page, &entries[0].id).expect("preview");
            assert!(preview.includes_ink);
            assert_eq!(preview.ink, vec![("ink.svg".to_string(), first.clone())]);
            assert_eq!(fs::read(page.join(format.file_name())).expect("unchanged text"), before);
            assert_eq!(fs::read_to_string(page.join("ink.svg")).expect("unchanged drawing"), second);
            assert_eq!(versions(&page).expect("unchanged history"), entries);
            restore_version(&page, &entries[0].id).expect("restore drawing");
            assert_eq!(fs::read_to_string(page.join("ink.svg")).expect("first drawing restored"), first);
            let saved = versions(&page).expect("backup");
            assert_eq!(version_preview(&page, &saved[0].id).expect("pre-restore preview").ink[0].1, second);
        }
    }

    #[test]
    fn checkpoints_pair_words_with_every_ink_layer_and_restore_absence() {
        for format in PageFormat::ALL {
            let (_temp, page) = setup("version-paired-state", format);
            super::super::save_body(&page, "words beside first ink").expect("first words");
            let first = ink("first");
            super::super::write_atomic(&page.join("ink.svg"), &first).expect("first layer");
            super::super::write_atomic(&page.join("ink-2.svg"), &ink("second layer")).expect("second layer");
            let checkpoint = versions(&page).expect("versions")[0].id.clone();
            // The pre-change checkpoint contains the first layer and its exact words.
            let preview = version_preview(&page, &checkpoint).expect("preview");
            assert_eq!(preview.page.body, "words beside first ink");
            assert_eq!(preview.ink, vec![("ink.svg".to_string(), first)]);
            super::super::save_body(&page, "later words").expect("later words");
            fs::create_dir_all(page.join("assets")).expect("assets");
            fs::write(page.join("assets/picture.bin"), b"kept attachment").expect("attachment");
            restore_version(&page, &checkpoint).expect("restore paired state");
            assert_eq!(super::super::load_page(&page).expect("loaded").body, "words beside first ink");
            assert!(!page.join("ink-2.svg").exists());
            assert_eq!(fs::read(page.join("assets/picture.bin")).expect("attachment untouched"), b"kept attachment");
            let oldest = versions(&page).expect("versions").last().expect("initial checkpoint").id.clone();
            restore_version(&page, &oldest).expect("restore no ink");
            assert!(!page.join("ink.svg").exists());
        }
    }

    #[test]
    fn deleting_the_last_stroke_preserves_its_drawing_despite_the_interval() {
        let (_temp, page) = setup("version-erase", PageFormat::Cmgfm);
        let drawing = ink("the drawing to erase");
        super::super::write_atomic(&page.join("ink.svg"), &drawing).expect("draw");
        remove_ink_file(&page.join("ink.svg")).expect("erase");
        assert!(!page.join("ink.svg").exists());
        let checkpoint = versions(&page).expect("versions")[0].id.clone();
        restore_version(&page, &checkpoint).expect("recover erased drawing");
        assert_eq!(fs::read_to_string(page.join("ink.svg")).expect("recovered"), drawing);
        remove_ink_file(&page.join("not-there.svg")).expect("already removed");
        fs::write(page.join("picture.svg"), "<svg/>").expect("picture");
        assert!(remove_ink_file(&page.join("picture.svg")).is_err());
        assert!(page.join("picture.svg").exists());
    }

    #[test]
    fn legacy_checkpoints_keep_current_identity_and_leave_handwriting_alone() {
        for format in PageFormat::ALL {
            let (_temp, page) = setup("version-legacy", format);
            let id = read_node(&page).expect("node").id;
            let original = fs::read_to_string(page.join(format.file_name())).expect("page");
            let legacy_id = new_id();
            let entry = version_dir(&page).join(&legacy_id);
            fs::create_dir_all(&entry).expect("legacy folder");
            fs::write(entry.join("version.toml"), format!("id = {}\ncreated = \"old\"\n", kv::quote(&legacy_id))).expect("legacy manifest");
            fs::write(entry.join(format.file_name()), with_id(format, &original, "another-page")).expect("legacy page");
            let drawing = ink("current ink");
            fs::write(page.join("ink.svg"), &drawing).expect("ink");
            super::super::save_body(&page, "current words").expect("words");
            assert!(!version_preview(&page, &legacy_id).expect("legacy preview").includes_ink);
            restore_version(&page, &legacy_id).expect("legacy restore");
            assert_eq!(read_node(&page).expect("node").id, id);
            assert_eq!(fs::read_to_string(page.join("ink.svg")).expect("current ink retained"), drawing);
            assert_ne!(super::super::load_page(&page).expect("restored").body, "current words");
        }
    }

    #[test]
    fn opening_an_interrupted_restore_recovers_the_whole_original_state() {
        let (_temp, page) = setup("version-interrupted-restore", PageFormat::Html);
        super::super::save_body(&page, "before restore").expect("words");
        let original = ink("before restore");
        fs::write(page.join("ink.svg"), &original).expect("ink");
        // Construct the exact on-disk boundary left by an interrupted process:
        // a complete backup and journal, followed by only some replacements.
        let state = current_state(&page).expect("current state");
        let backup = publish(&page, &state).expect("durable backup");
        fs::write(journal_path(&page), format!("backup = {}\n", kv::quote(&backup))).expect("journal");
        fs::write(page.join("ink.svg"), ink("partially restored")).expect("replaced ink");
        fs::write(page.join("ink-2.svg"), ink("new layer from target")).expect("extra layer");
        let loaded = super::super::load_page(&page).expect("open recovers first");
        assert_eq!(loaded.body, "before restore");
        assert_eq!(fs::read_to_string(page.join("ink.svg")).expect("original drawing"), original);
        assert!(!page.join("ink-2.svg").exists());
        assert!(!journal_path(&page).exists());
    }

    #[test]
    fn page_metadata_edits_use_the_recovered_body_after_an_interrupted_restore() {
        type Edit = fn(&Path) -> Result<()>;
        let edits: [Edit; 4] = [
            |page| super::super::set_direction(page, Some(nocturne_model::Dir::Rtl)),
            |page| super::super::set_table_columns(page, &Default::default()),
            |page| super::super::set_justified(page, &Default::default()),
            |page| super::super::set_containers(page, &[]),
        ];
        for format in PageFormat::ALL {
            for edit in edits {
                let (_temp, page) = setup("version-interrupted-metadata-edit", format);
                let body = if format == PageFormat::Html { "<p>before restore</p>" } else { "before restore" };
                super::super::save_body(&page, body).expect("words");
                let state = current_state(&page).expect("current state");
                let backup = publish(&page, &state).expect("durable backup");
                let file = page.join(format.file_name());
                let partial = fs::read_to_string(&file).expect("page").replace("before restore", "interrupted revision");
                fs::write(journal_path(&page), format!("backup = {}\n", kv::quote(&backup))).expect("journal");
                fs::write(file, partial).expect("partially restored page");

                edit(&page).expect("edit after rollback");
                assert_eq!(super::super::load_page(&page).expect("reopen").body.trim(), body);
                assert!(!journal_path(&page).exists());
            }
        }
    }

    #[test]
    fn incomplete_or_unsafe_history_is_neither_previewed_nor_restored() {
        let (_temp, page) = setup("version-invalid", PageFormat::Html);
        fs::write(page.join("ink.svg"), ink("kept drawing")).expect("ink");
        super::super::save_body(&page, "kept words").expect("words");
        let id = versions(&page).expect("history")[0].id.clone();
        let before_page = fs::read(page.join("index.html")).expect("page");
        let before_ink = fs::read(page.join("ink.svg")).expect("ink");
        let before_count = versions(&page).expect("history").len();
        fs::remove_file(version_dir(&page).join(&id).join("ink.svg")).expect("incomplete snapshot");
        assert!(version_preview(&page, &id).is_err());
        assert!(restore_version(&page, &id).is_err());
        assert_eq!(versions(&page).expect("invalid ignored").len(), before_count - 1);
        assert_eq!(fs::read(page.join("index.html")).expect("page unchanged"), before_page);
        assert_eq!(fs::read(page.join("ink.svg")).expect("ink unchanged"), before_ink);
        assert!(restore_version(&page, "../../index.html").is_err());
        assert!(version_preview(&page, "../../index.html").is_err());
    }

    #[test]
    fn only_a_pending_rollback_requires_history_to_open_the_page() {
        let (_temp, page) = setup("damaged-history", PageFormat::Cmgfm);
        let before = super::super::load_page(&page).expect("original page").body;
        fs::create_dir(page.join(".nocturne")).expect("metadata");
        fs::write(version_dir(&page), b"unusable history").expect("block history");
        assert_eq!(super::super::load_page(&page).expect("readable page").body, before);
        assert!(super::super::save_body(&page, "must not be written").is_err());
        fs::write(journal_path(&page), format!("backup = {}\n", kv::quote(&new_id()))).expect("journal");
        assert!(super::super::load_page(&page).is_err());
        fs::remove_file(version_dir(&page)).expect("remove blocker");
        assert!(super::super::load_page(&page).is_err(), "a missing rollback snapshot must stop recovery");
        assert!(journal_path(&page).is_file());
    }

    #[test]
    fn history_creation_failure_preserves_both_page_and_drawing() {
        let (_temp, page) = setup("version-write-failure", PageFormat::Cmgfm);
        let before = fs::read(page.join("index.md")).expect("page");
        fs::write(page.join(".nocturne"), b"a file prevents history creation").expect("block history");
        assert!(super::super::save_body(&page, "must not be written").is_err());
        assert!(super::super::write_atomic(&page.join("ink.svg"), &ink("must not be written")).is_err());
        assert_eq!(fs::read(page.join("index.md")).expect("page unchanged"), before);
        assert!(!page.join("ink.svg").exists());
    }

    #[test]
    fn restoring_never_overwrites_an_ordinary_picture_with_historical_ink() {
        let (_temp, page) = setup("version-ink-conflict", PageFormat::Cmgfm);
        fs::write(page.join("ink-2.svg"), ink("historical drawing")).expect("ink");
        super::super::save_body(&page, "new words").expect("checkpoint");
        let id = versions(&page).expect("versions")[0].id.clone();
        fs::write(page.join("ink-2.svg"), "<svg><title>ordinary picture</title></svg>").expect("ordinary picture");
        assert!(restore_version(&page, &id).is_err());
        assert_eq!(super::super::load_page(&page).expect("still opens").body, "new words");
        assert_eq!(fs::read_to_string(page.join("ink-2.svg")).expect("picture"), "<svg><title>ordinary picture</title></svg>");
        assert!(!journal_path(&page).exists());
    }

    #[test]
    fn checkpoint_frequency_and_retention_are_bounded_on_real_files() {
        let (_temp, page) = setup("version-retention", PageFormat::Cmgfm);
        for n in 0..100 {
            super::super::save_body(&page, &format!("rapid save {n}")).expect("save");
        }
        assert_eq!(versions(&page).expect("throttled").len(), 1);
        for n in 0..MAX_VERSIONS + 3 {
            fs::write(page.join("index.md"), format!("unique forced checkpoint {n}")).expect("current state");
            snapshot_current(&page, true).expect("forced checkpoint");
        }
        let history = versions(&page).expect("bounded history");
        assert_eq!(history.len(), MAX_VERSIONS);
        assert!(history.iter().map(|version| version.bytes).sum::<u64>() <= MAX_VERSION_BYTES);
        assert_eq!(
            version_preview(&page, &history[0].id).expect("latest retained").page.body,
            format!("unique forced checkpoint {}", MAX_VERSIONS + 2)
        );
    }

    #[test]
    fn a_failed_file_replacement_keeps_a_recoverable_prechange_checkpoint() {
        let (_temp, page) = setup("version-replace-failure", PageFormat::Html);
        let original = fs::read(page.join("index.html")).expect("original");
        super::super::save_body(&page, "new words").expect("save");
        let checkpoint = versions(&page).expect("versions")[0].id.clone();
        let current = fs::read(page.join("index.html")).expect("current page");
        // A directory in the way is a real filesystem failure, without changing
        // permissions or relying on whether tests run as an administrator.
        let path = page.join("ink.svg");
        fs::create_dir(&path).expect("blocking directory");
        assert!(super::super::write_atomic(&path, &ink("cannot replace a directory")).is_err());
        assert_eq!(fs::read(version_dir(&page).join(checkpoint).join("index.html")).expect("checkpoint retained"), original);
        assert_eq!(fs::read(page.join("index.html")).expect("current words"), current);
    }

    #[test]
    fn byte_retention_counts_handwriting_as_well_as_page_files() {
        let (_temp, page) = setup("version-byte-budget", PageFormat::Html);
        history_directory(&page, true).expect("history folder");
        let mut ids = Vec::new();
        for _ in 0..3 {
            let id = new_id();
            let entry = version_dir(&page).join(&id);
            fs::create_dir(&entry).expect("version folder");
            fs::write(entry.join("index.html"), "<html><body>small text</body></html>").expect("small page");
            let drawing = fs::File::create(entry.join("ink.svg")).expect("large ink file");
            drawing.set_len(MAX_PAGE_BYTES as u64).expect("large real file");
            let manifest = format!("schema = \"2\"\nid = {}\npage = \"index.html\"\nink_count = 1\nink_0 = \"ink.svg\"\n", kv::quote(&id));
            fs::write(entry.join("version.toml"), manifest).expect("manifest");
            ids.push(id);
        }
        prune(&page, PageFormat::Html).expect("prune total bytes");
        let saved = versions(&page).expect("bounded versions");
        assert_eq!(saved.len(), 2);
        assert!(saved.iter().map(|version| version.bytes).sum::<u64>() <= MAX_VERSION_BYTES);
        assert!(!version_dir(&page).join(&ids[0]).exists(), "oldest large drawing was removed");
    }

    #[test]
    fn sync_ink_conflicts_are_never_adopted_checkpointed_or_deleted_by_restore() {
        let (_temp, page) = setup("version-ink-conflicts", PageFormat::Cmgfm);
        let remote = ink("incoming conflict stays available for review");
        fs::write(page.join("ink.conflict-123.svg"), &remote).expect("first conflict");
        fs::write(page.join("ink-2.conflict-123-2.svg"), &remote).expect("second conflict");
        fs::write(page.join("ink.svg"), ink("current layer")).expect("current ink");
        assert_eq!(super::super::ink_files(&page), vec!["ink.svg".to_string()]);
        super::super::save_body(&page, "new words").expect("checkpoint");
        let id = versions(&page).expect("versions")[0].id.clone();
        let preview = version_preview(&page, &id).expect("preview");
        assert_eq!(preview.ink.len(), 1);
        assert_eq!(preview.ink[0].0, "ink.svg");
        remove_ink_file(&page.join("ink.svg")).expect("erase actual ink");
        assert!(remove_ink_file(&page.join("ink.conflict-123.svg")).is_err());
        restore_version(&page, &id).expect("restore actual ink");
        for name in ["ink.conflict-123.svg", "ink-2.conflict-123-2.svg"] {
            assert_eq!(fs::read_to_string(page.join(name)).expect("conflict left untouched"), remote);
            assert!(!version_dir(&page).join(&id).join(name).exists());
        }
    }

    #[test]
    fn ink_erase_works_without_a_page_and_missing_ink_is_already_erased() {
        let temp = TempDir::new("ink-no-page");
        let path = temp.path().join("ink.svg");
        remove_ink_file(&path).expect("missing ink without page");
        super::super::write_atomic(&path, &ink("standalone drawing")).expect("standalone ink");
        remove_ink_file(&path).expect("erase standalone ink");
        assert!(!path.exists());
        assert!(!temp.path().join(".nocturne").exists());
    }

    #[test]
    fn incomplete_primary_ink_is_erased_only_after_its_exact_original_is_kept() {
        for is_page in [false, true] {
            let (temp, page) = setup("ink-preserved-original", PageFormat::Html);
            let dir = if is_page { page } else { temp.path().to_path_buf() };
            let path = dir.join("ink.svg");
            let original = "<svg><path d=\"unsupported original outline\"/></svg>";
            fs::write(&path, original).expect("incomplete original");
            assert!(remove_ink_file(&path).is_err(), "an ordinary picture cannot be silently removed");
            assert_eq!(fs::read_to_string(&path).expect("original retained"), original);
            fs::write(dir.join("ink.svg.bak"), "an unrelated earlier backup").expect("earlier backup");
            assert!(remove_ink_file(&path).is_err(), "a different backup is not sufficient");
            fs::write(dir.join("ink-2.svg.bak"), original).expect("keep exact original");
            remove_ink_file(&path).expect("erase after keeping exact original");
            assert!(!path.exists());
            assert_eq!(fs::read_to_string(dir.join("ink-2.svg.bak")).expect("kept original"), original);
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_history_and_snapshot_files_are_refused() {
        use std::os::unix::fs::symlink;
        let (temp, page) = setup("version-symlink", PageFormat::Cmgfm);
        super::super::save_body(&page, "kept").expect("save");
        let id = versions(&page).expect("versions")[0].id.clone();
        let snapshot = version_dir(&page).join(&id).join("index.md");
        fs::remove_file(&snapshot).expect("remove snapshot");
        let external = temp.path().join("external.md");
        fs::write(&external, "outside the page").expect("external");
        symlink(&external, &snapshot).expect("snapshot symlink");
        assert!(version_preview(&page, &id).is_err());
        assert!(restore_version(&page, &id).is_err());
        fs::remove_dir_all(page.join(".nocturne")).expect("remove history");
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).expect("outside folder");
        symlink(&outside, page.join(".nocturne")).expect("history symlink");
        assert!(super::super::save_body(&page, "refused").is_err());
        assert!(fs::read_dir(outside).expect("outside unchanged").next().is_none());
    }
}
