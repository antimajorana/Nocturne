//! Two-phase three-way reconciliation for local-first notebook sync.

pub(super) mod drive;

use crate::sync::kdrive::{KDriveClient, RemoteEntry};
use crate::sync::manifest::{
    LocalEntry, ManifestEntry, guard_pending_restores, is_excluded_rel_path, load_manifest, make_target_key, manifest_path_for, save_manifest,
    scan_local_tree, scan_recycled_prefixes, sha256_bytes, sha256_file, unix_now_secs,
};
use crate::sync::transport::{SecretStore, SyncHttpClient};
use crate::sync::{KDRIVE_TOKEN_KEY, SyncConfig, SyncError, SyncReport};
use nocturne_model::id::new_id;
use nocturne_store::Settings;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const STAGE_DIR_NAME: &str = ".nocturne-sync-stage";
const LOCKED_RUN_PREFIX: &str = "locked-run-";
const TRASH_DIR_NAME: &str = ".sync-trash";
const MAX_SAFE_DELETE_COUNT: usize = 10;

#[derive(Clone, Debug)]
struct StagedDownload {
    rel_path: String,
    staged_file: PathBuf,
    expected_local_sha256: Option<String>,
    downloaded_sha256: String,
    downloaded_size: u64,
    remote_id: u64,
    remote_fingerprint: String,
    force_conflict_copy: bool,
}

#[derive(Clone, Debug)]
struct StagedLocalTrash {
    rel_path: String,
    expected_local_sha256: String,
}

/// Output of [`stage_sync`], ready to be installed by [`apply_staged_sync`].
#[derive(Debug)]
pub struct StagedSync {
    local_root: PathBuf,
    manifest_path: PathBuf,
    target_key: String,
    _stage: SyncStage,
    manifest_entries: BTreeMap<String, ManifestEntry>,
    manifest_page_ids: BTreeMap<String, String>,
    omitted_folders: BTreeSet<String>,
    downloads: Vec<StagedDownload>,
    local_trashes: Vec<StagedLocalTrash>,
    page_guards: BTreeMap<String, drive::PageGuard>,
    local_moves: Vec<(String, String)>,
    pub report: SyncReport,
    pub discovered_drive_id: Option<u64>,
}

#[derive(Debug)]
struct SyncStage {
    dir: PathBuf,
    _lock: File,
}

fn lock_sync_file(lock_path: &Path) -> Result<File, SyncError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    let lock = match options.clone().create_new(true).open(lock_path) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let meta = std::fs::symlink_metadata(lock_path).map_err(|e| SyncError::Io(format!("inspect sync lock {}: {e}", lock_path.display())))?;
            if !meta.is_file() {
                return Err(SyncError::SafetyRefused(format!("the sync lock must be a regular file: {}", lock_path.display())));
            }
            options.open(lock_path)
        }
        result => result,
    }
    .map_err(|e| SyncError::Io(format!("open sync lock {}: {e}", lock_path.display())))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(SyncError::SafetyRefused("a sync is already in progress for this notebooks folder".into())),
        Err(TryLockError::Error(e)) => return Err(SyncError::Io(format!("lock sync file {}: {e}", lock_path.display()))),
    }
    Ok(lock)
}

impl SyncStage {
    fn acquire(local_root: &Path) -> Result<Self, SyncError> {
        let parent = private_sync_dir(local_root, STAGE_DIR_NAME)?;
        // Keep a stable lock file so separate processes always lock the same file.
        let lock_path = parent.join(".lock");
        let lock = lock_sync_file(&lock_path)?;

        // With the lock held, only a previous interrupted run can have left one of these folders.
        // Earlier Nocturne versions used run-* folders and did not take this lock.
        if let Ok(entries) = std::fs::read_dir(&parent) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if let Some(id) = name.to_str().and_then(|name| name.strip_prefix(LOCKED_RUN_PREFIX))
                    && id.len() == 20
                    && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        let dir = parent.join(format!("{LOCKED_RUN_PREFIX}{}", new_id()));
        std::fs::create_dir(&dir).map_err(|e| SyncError::Io(format!("create stage dir {}: {e}", dir.display())))?;
        Ok(Self { dir, _lock: lock })
    }
}

impl Drop for SyncStage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl StagedSync {
    /// Newly installed markers are no longer vacant. Later attachments must
    /// land under this verified page, even if a writer swaps the directory.
    fn installed(&mut self, download: &StagedDownload, changed: &mut impl FnMut(LocalChange<'_>)) {
        if let Some(guard) = self.page_guards.get_mut(&download.rel_path) {
            *guard = match self.manifest_page_ids.get(&download.rel_path) {
                Some(id) => drive::PageGuard::Existing(id.clone()),
                None => drive::PageGuard::Marker(Some(download.downloaded_sha256.clone())),
            };
        }
        download.notify_installed(changed);
    }

    /// Relative paths of local files that were written or will be written/trashed by this sync pass.
    pub fn touched_local_paths(&self) -> Vec<&str> {
        self.downloads
            .iter()
            .map(|d| d.rel_path.as_str())
            .chain(self.local_trashes.iter().map(|t| t.rel_path.as_str()))
            .chain(self.report.conflicts.iter().map(String::as_str))
            .chain(self.local_moves.iter().flat_map(|(from, to)| [from.as_str(), to.as_str()]))
            .collect()
    }
}

/// Phase 1: runs network discovery, uploads local-only changes, and stages remote downloads into
/// `<local_root>/.nocturne-sync-stage/<run_id>/` without mutating any live local notebook file.
/// The notebook root stays locked until the staged sync is applied or dropped.
pub fn stage_sync(
    local_root: &Path,
    settings: &Settings,
    config: &SyncConfig,
    http: &dyn SyncHttpClient,
    secrets: &dyn SecretStore,
    cancel: Option<&AtomicBool>,
) -> Result<StagedSync, SyncError> {
    guard_pending_restores(local_root, cancel)?;
    match super::SyncProvider::load(settings) {
        super::SyncProvider::GoogleDrive { document, library, archive_id, .. } => {
            if library != super::drive_library_key(local_root) {
                return Err(SyncError::SafetyRefused("This sync file belongs to another library. Select the file for this library.".into()));
            }
            let file = super::provider::open_drive_document(&document, local_root)?;
            return drive::stage_drive_sync(local_root, settings, file.as_ref(), Some(&archive_id), cancel);
        }
        super::SyncProvider::Off => return Err(SyncError::NotConfigured("Choose a provider in Cloud Sync.".into())),
        super::SyncProvider::KDrive => {}
    }
    if !http.is_supported() {
        return Err(SyncError::Unsupported("kDrive sync is not available in this build".into()));
    }
    let token = secrets
        .get_secret(KDRIVE_TOKEN_KEY)?
        .ok_or_else(|| SyncError::NotConfigured("enter a kDrive Personal API Token in Cloud Sync settings".into()))?;
    let client = KDriveClient::new(http, &config.endpoint, &token, cancel)?;
    let stage = SyncStage::acquire(local_root)?;

    let (drive_id, discovered_drive_id) = match config.drive_id {
        Some(id) => (id, None),
        None => {
            let id = client.discover_drive_id()?;
            (id, Some(id))
        }
    };
    let (sync_root_id, normalized_remote) = client.ensure_sync_root(drive_id, &config.remote_path)?;
    let local_files = scan_local_tree(local_root, cancel)?;
    let recycled_prefixes = scan_recycled_prefixes(local_root);
    let (remote_files, remote_dirs) = client.walk_subtree(drive_id, sync_root_id)?;

    let manifest_path = manifest_path_for(settings);
    let target_key = make_target_key(local_root, &config.endpoint, drive_id, &normalized_remote);
    let baseline = load_manifest(&manifest_path, &target_key)?.unwrap_or_default().entries;
    guard_pending_restores(local_root, cancel)?;

    stage_sync_into_dir(
        &client,
        drive_id,
        discovered_drive_id,
        sync_root_id,
        normalized_remote,
        local_root,
        &local_files,
        &recycled_prefixes,
        &remote_files,
        remote_dirs,
        manifest_path,
        target_key,
        baseline,
        stage,
        unix_now_secs(),
        config,
        cancel,
    )
}

/// A whole notebook stays local to Trash. Keep its remote files and baseline
/// intact until it is restored. A changed remote copy needs an explicit review
/// before a move or download can resurrect it in the active library.
fn trashed_notebooks(root: &Path) -> Result<BTreeSet<String>, SyncError> {
    Ok(nocturne_store::notebook_trash::reserved_names(root)
        .map_err(|error| SyncError::SafetyRefused(error.to_string()))?
        .into_iter()
        .filter(|name| !is_excluded_rel_path(name))
        .collect())
}

fn in_trash<'a>(rel: &'a str, trash: &BTreeSet<String>) -> Option<&'a str> {
    let name = rel.split('/').next()?;
    trash.contains(name).then_some(name)
}

fn restore_before_sync(name: &str) -> SyncError {
    SyncError::SafetyRefused(format!("The notebook {name} changed while in Trash. Restore it from the library's Trash, then sync again."))
}

fn is_recycled_rel_path(rel: &str, recycled_prefixes: &BTreeSet<String>) -> bool {
    recycled_prefixes.iter().any(|pfx| rel == pfx || rel.starts_with(&format!("{pfx}/")))
}

#[allow(clippy::too_many_arguments)]
fn stage_sync_into_dir(
    client: &KDriveClient<'_>,
    drive_id: u64,
    discovered_drive_id: Option<u64>,
    sync_root_id: u64,
    normalized_remote: String,
    local_root: &Path,
    local_files: &BTreeMap<String, LocalEntry>,
    recycled_prefixes: &BTreeSet<String>,
    remote_files: &BTreeMap<String, RemoteEntry>,
    mut remote_dirs: BTreeMap<String, u64>,
    manifest_path: PathBuf,
    target_key: String,
    baseline: BTreeMap<String, ManifestEntry>,
    stage: SyncStage,
    now: u64,
    config: &SyncConfig,
    cancel: Option<&AtomicBool>,
) -> Result<StagedSync, SyncError> {
    let stage_dir = &stage.dir;
    let mut all_paths = BTreeSet::new();
    all_paths.extend(local_files.keys().cloned());
    all_paths.extend(remote_files.keys().cloned());
    all_paths.extend(baseline.keys().cloned());

    let trash = trashed_notebooks(local_root)?;
    if !trash.is_empty() {
        for rel in &all_paths {
            if let Some(name) = in_trash(rel, &trash)
                && (local_files.contains_key(rel)
                    || remote_files.get(rel).map(|r| r.fingerprint()) != baseline.get(rel).map(|b| b.remote_fingerprint.clone()))
            {
                return Err(restore_before_sync(name));
            }
        }
        all_paths.retain(|rel| in_trash(rel, &trash).is_none());
    }

    // Pre-scan deletion circuit breakers BEFORE performing any remote upload or delete!
    // Explicitly recycled items in `<notebook>/.nocturne/recycle-bin` always trash their remote
    // counterpart (up to 50 files per pass) even when `propagate_deletes == false` so deleted
    // pages/sections do not reappear on the next sync.
    let mut planned_remote_deletes: Vec<(String, u64)> = Vec::new();
    let mut deferred_recycled: BTreeSet<String> = BTreeSet::new();
    let mut planned_local_deletes: Vec<StagedLocalTrash> = Vec::new();
    if config.propagate_deletes && !baseline.is_empty() && (local_files.is_empty() || remote_files.is_empty()) {
        return Err(SyncError::SafetyRefused("refusing to propagate deletions because one side of the sync folder is completely empty".into()));
    }
    let mut unrecycled_deletes = 0usize;
    for rel in &all_paths {
        if is_excluded_rel_path(rel) {
            continue;
        }
        match (local_files.get(rel), remote_files.get(rel), baseline.get(rel)) {
            (Some(l), None, Some(b)) if config.propagate_deletes && l.sha256 == b.local_sha256 => {
                unrecycled_deletes += 1;
                planned_local_deletes.push(StagedLocalTrash { rel_path: rel.clone(), expected_local_sha256: b.local_sha256.clone() });
            }
            (None, Some(r), Some(b)) if r.fingerprint() == b.remote_fingerprint => {
                let explicitly_recycled = is_recycled_rel_path(rel, recycled_prefixes);
                if explicitly_recycled {
                    if planned_remote_deletes.len() < 50 {
                        planned_remote_deletes.push((rel.clone(), r.id));
                    } else {
                        deferred_recycled.insert(rel.clone());
                    }
                } else if config.propagate_deletes {
                    unrecycled_deletes += 1;
                    planned_remote_deletes.push((rel.clone(), r.id));
                }
            }
            _ => {}
        }
    }
    if config.propagate_deletes && (unrecycled_deletes > MAX_SAFE_DELETE_COUNT || (!baseline.is_empty() && unrecycled_deletes * 2 > baseline.len())) {
        return Err(SyncError::SafetyRefused(format!(
            "refusing to delete {unrecycled_deletes} files in one sync pass (limit {MAX_SAFE_DELETE_COUNT}); turn off delete propagation or delete manually"
        )));
    }

    let mut next_manifest = baseline.clone();
    let mut downloads = Vec::new();
    let mut report = SyncReport { drive_id, remote_path: normalized_remote, finished_unix_secs: now, ..SyncReport::default() };
    let mut stage_counter = 0usize;

    for rel in all_paths {
        if cancel.is_some_and(|f| f.load(Ordering::Relaxed)) {
            return Err(SyncError::Cancelled);
        }
        if is_excluded_rel_path(&rel) {
            continue;
        }
        let loc = local_files.get(&rel);
        let rem = remote_files.get(&rel);
        let base = baseline.get(&rel);

        match (loc, rem, base) {
            (Some(l), Some(r), Some(b)) => {
                let local_changed = l.sha256 != b.local_sha256;
                let remote_changed = r.fingerprint() != b.remote_fingerprint;
                match (local_changed, remote_changed) {
                    (false, false) => {
                        report.unchanged += 1;
                    }
                    (true, false) => {
                        let (uploaded, sent_sha, sent_size) =
                            upload_local_rel(client, drive_id, sync_root_id, local_root, &rel, l, &mut remote_dirs)?;
                        next_manifest.insert(
                            rel.clone(),
                            ManifestEntry {
                                local_sha256: sent_sha,
                                local_size: sent_size,
                                remote_id: uploaded.id,
                                remote_fingerprint: uploaded.fingerprint(),
                                synced_unix_secs: now,
                            },
                        );
                        report.uploaded.push(rel);
                    }
                    (false, true) => {
                        stage_counter += 1;
                        let staged = stage_remote_download(client, drive_id, r, stage_dir, stage_counter, &rel, Some(l.sha256.clone()), false)?;
                        // If kDrive populated `hash` asynchronously without content changing (`downloaded_sha256 == l.sha256`),
                        // refresh the manifest fingerprint directly without rewriting the local file or adding a version snapshot.
                        if staged.downloaded_sha256 == l.sha256 {
                            let _ = std::fs::remove_file(&staged.staged_file);
                            next_manifest.insert(
                                rel,
                                ManifestEntry {
                                    local_sha256: l.sha256.clone(),
                                    local_size: l.size,
                                    remote_id: r.id,
                                    remote_fingerprint: r.fingerprint(),
                                    synced_unix_secs: now,
                                },
                            );
                            report.unchanged += 1;
                        } else {
                            downloads.push(staged);
                        }
                    }
                    (true, true) => {
                        // Download remote bytes FIRST:
                        // - If `downloaded_sha256 == l.sha256`, both sides made identical edits -> unchanged.
                        // - If `downloaded_sha256 == b.local_sha256`, remote content never changed since baseline
                        //   (e.g. kDrive's async `hash` arrived after upload) -> upload local edit without false conflict!
                        // - Otherwise persist remote conflict copy BEFORE uploading local over remote!
                        stage_counter += 1;
                        let staged = stage_remote_download(client, drive_id, r, stage_dir, stage_counter, &rel, Some(l.sha256.clone()), true)?;
                        if staged.downloaded_sha256 == l.sha256 {
                            let _ = std::fs::remove_file(&staged.staged_file);
                            next_manifest.insert(
                                rel,
                                ManifestEntry {
                                    local_sha256: l.sha256.clone(),
                                    local_size: l.size,
                                    remote_id: r.id,
                                    remote_fingerprint: r.fingerprint(),
                                    synced_unix_secs: now,
                                },
                            );
                            report.unchanged += 1;
                        } else if staged.downloaded_sha256 == b.local_sha256 {
                            let _ = std::fs::remove_file(&staged.staged_file);
                            let (uploaded, sent_sha, sent_size) =
                                upload_local_rel(client, drive_id, sync_root_id, local_root, &rel, l, &mut remote_dirs)?;
                            next_manifest.insert(
                                rel.clone(),
                                ManifestEntry {
                                    local_sha256: sent_sha,
                                    local_size: sent_size,
                                    remote_id: uploaded.id,
                                    remote_fingerprint: uploaded.fingerprint(),
                                    synced_unix_secs: now,
                                },
                            );
                            report.uploaded.push(rel);
                        } else {
                            let conflict_rel = keep_conflict(local_root, &staged, now, &|| Ok(()))?;
                            report.conflicts.push(conflict_rel);
                            let (uploaded, sent_sha, sent_size) =
                                upload_local_rel(client, drive_id, sync_root_id, local_root, &rel, l, &mut remote_dirs)?;
                            next_manifest.insert(
                                rel.clone(),
                                ManifestEntry {
                                    local_sha256: sent_sha,
                                    local_size: sent_size,
                                    remote_id: uploaded.id,
                                    remote_fingerprint: uploaded.fingerprint(),
                                    synced_unix_secs: now,
                                },
                            );
                        }
                    }
                }
            }
            (Some(l), Some(r), None) => {
                // First sync with file present on both sides and no baseline: compare SHA-256!
                stage_counter += 1;
                let staged = stage_remote_download(client, drive_id, r, stage_dir, stage_counter, &rel, Some(l.sha256.clone()), true)?;
                if staged.downloaded_sha256 == l.sha256 {
                    let _ = std::fs::remove_file(&staged.staged_file);
                    next_manifest.insert(
                        rel,
                        ManifestEntry {
                            local_sha256: l.sha256.clone(),
                            local_size: l.size,
                            remote_id: r.id,
                            remote_fingerprint: r.fingerprint(),
                            synced_unix_secs: now,
                        },
                    );
                    report.unchanged += 1;
                } else {
                    let conflict_rel = keep_conflict(local_root, &staged, now, &|| Ok(()))?;
                    report.conflicts.push(conflict_rel);
                    let (uploaded, sent_sha, sent_size) = upload_local_rel(client, drive_id, sync_root_id, local_root, &rel, l, &mut remote_dirs)?;
                    next_manifest.insert(
                        rel.clone(),
                        ManifestEntry {
                            local_sha256: sent_sha,
                            local_size: sent_size,
                            remote_id: uploaded.id,
                            remote_fingerprint: uploaded.fingerprint(),
                            synced_unix_secs: now,
                        },
                    );
                }
            }
            (Some(l), None, None) => {
                let (uploaded, sent_sha, sent_size) = upload_local_rel(client, drive_id, sync_root_id, local_root, &rel, l, &mut remote_dirs)?;
                next_manifest.insert(
                    rel.clone(),
                    ManifestEntry {
                        local_sha256: sent_sha,
                        local_size: sent_size,
                        remote_id: uploaded.id,
                        remote_fingerprint: uploaded.fingerprint(),
                        synced_unix_secs: now,
                    },
                );
                report.uploaded.push(rel);
            }
            (None, Some(r), None) => {
                stage_counter += 1;
                let staged = stage_remote_download(client, drive_id, r, stage_dir, stage_counter, &rel, None, false)?;
                downloads.push(staged);
            }
            (Some(l), None, Some(b)) => {
                // Remote was deleted since baseline. Modify ALWAYS beats delete; otherwise honour propagate_deletes.
                if l.sha256 != b.local_sha256 || !config.propagate_deletes {
                    let (uploaded, sent_sha, sent_size) = upload_local_rel(client, drive_id, sync_root_id, local_root, &rel, l, &mut remote_dirs)?;
                    next_manifest.insert(
                        rel.clone(),
                        ManifestEntry {
                            local_sha256: sent_sha,
                            local_size: sent_size,
                            remote_id: uploaded.id,
                            remote_fingerprint: uploaded.fingerprint(),
                            synced_unix_secs: now,
                        },
                    );
                    report.uploaded.push(rel);
                }
            }
            (None, Some(r), Some(b)) => {
                // Local was deleted since baseline. Remote modify ALWAYS beats delete; otherwise
                // honour explicit local recycle-bin deletion (including items deferred past the
                // 50-item batch cap) or `propagate_deletes`.
                let planned_trash = planned_remote_deletes.iter().any(|(p, _)| p == &rel);
                if r.fingerprint() != b.remote_fingerprint {
                    stage_counter += 1;
                    let staged = stage_remote_download(client, drive_id, r, stage_dir, stage_counter, &rel, None, false)?;
                    downloads.push(staged);
                } else if deferred_recycled.contains(&rel) {
                    // Keep the baseline entry in `next_manifest` without downloading so the next
                    // sync pass trashes the next batch instead of resurrecting deleted files locally.
                } else if !planned_trash {
                    stage_counter += 1;
                    let staged = stage_remote_download(client, drive_id, r, stage_dir, stage_counter, &rel, None, false)?;
                    downloads.push(staged);
                }
            }
            (None, None, Some(_)) => {
                next_manifest.remove(&rel);
            }
            (None, None, None) => {}
        }
    }

    for (rel, file_id) in planned_remote_deletes {
        if cancel.is_some_and(|f| f.load(Ordering::Relaxed)) {
            return Err(SyncError::Cancelled);
        }
        client.trash_file(drive_id, file_id)?;
        next_manifest.remove(&rel);
        report.trashed_remote.push(rel);
    }

    Ok(StagedSync {
        local_root: local_root.to_path_buf(),
        manifest_path,
        target_key,
        _stage: stage,
        manifest_entries: next_manifest,
        manifest_page_ids: BTreeMap::new(),
        omitted_folders: BTreeSet::new(),
        downloads,
        local_trashes: planned_local_deletes,
        page_guards: BTreeMap::new(),
        local_moves: Vec::new(),
        report,
        discovered_drive_id,
    })
}

fn upload_local_rel(
    client: &KDriveClient<'_>,
    drive_id: u64,
    sync_root_id: u64,
    local_root: &Path,
    rel_path: &str,
    local: &LocalEntry,
    remote_dirs: &mut BTreeMap<String, u64>,
) -> Result<(RemoteEntry, String, u64), SyncError> {
    let (parent_rel, file_name) = match rel_path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", rel_path),
    };
    let parent_id = client.ensure_rel_dir(drive_id, sync_root_id, parent_rel, remote_dirs)?;
    let full = local_path_for(local_root, rel_path)?;
    let bytes = std::fs::read(&full).map_err(|e| SyncError::Io(format!("read {}: {e}", full.display())))?;
    let sent_sha = sha256_bytes(&bytes);
    let sent_size = bytes.len() as u64;
    let uploaded = client.upload_file(drive_id, parent_id, file_name, &bytes, local.mtime_secs)?;
    Ok((uploaded, sent_sha, sent_size))
}

fn stage_remote_download(
    client: &KDriveClient<'_>,
    drive_id: u64,
    remote: &RemoteEntry,
    stage_dir: &Path,
    idx: usize,
    rel_path: &str,
    expected_local_sha256: Option<String>,
    force_conflict_copy: bool,
) -> Result<StagedDownload, SyncError> {
    let bytes = client.download_file(drive_id, remote.id)?;
    let downloaded_sha256 = sha256_bytes(&bytes);
    let downloaded_size = bytes.len() as u64;
    let staged_file = stage_dir.join(format!("item-{idx}.part"));
    std::fs::write(&staged_file, &bytes).map_err(|e| SyncError::Io(format!("write stage {}: {e}", staged_file.display())))?;
    Ok(StagedDownload {
        rel_path: rel_path.to_string(),
        staged_file,
        expected_local_sha256,
        downloaded_sha256,
        downloaded_size,
        remote_id: remote.id,
        remote_fingerprint: remote.fingerprint(),
        force_conflict_copy,
    })
}

/// Phase 2: applies staged changes with atomic file replacements, re-checking
/// each target so concurrent local edits made during sync are preserved.
pub fn apply_staged_sync(staged: StagedSync, settings: &Settings) -> Result<SyncReport, SyncError> {
    apply_staged_sync_observing_moves(staged, settings, |_, _| {})
}

/// Reports each completed directory rename even if a later download or checkpoint
/// fails. Callers with an open editor can follow the page at its new location.
pub fn apply_staged_sync_observing_moves(
    staged: StagedSync,
    settings: &Settings,
    mut moved: impl FnMut(&str, &str),
) -> Result<SyncReport, SyncError> {
    apply_staged_sync_observing(staged, settings, |change| {
        if let LocalChange::Moved(from, to) = change {
            moved(from, to);
        }
    })
}

/// A completed local change, even if a later download or checkpoint fails.
/// Paths are relative to the library. Existing conflict copies reused on retry
/// are also reported, so the review reminder can recover from an interruption.
#[derive(Debug)]
pub enum LocalChange<'a> {
    Moved(&'a str, &'a str),
    Installed(&'a str),
    Conflict(&'a str),
    Trashed(&'a str),
}

pub fn apply_staged_sync_observing(
    mut staged: StagedSync,
    settings: &Settings,
    mut changed: impl FnMut(LocalChange<'_>),
) -> Result<SyncReport, SyncError> {
    for conflict in &staged.report.conflicts {
        changed(LocalChange::Conflict(conflict));
    }
    guard_pending_restores(&staged.local_root, None)?;
    let trash = trashed_notebooks(&staged.local_root)?;
    for rel in staged.downloads.iter().map(|d| d.rel_path.as_str()).chain(staged.local_moves.iter().map(|(_, to)| to.as_str())) {
        if let Some(name) = in_trash(rel, &trash) {
            return Err(restore_before_sync(name));
        }
    }
    let now = unix_now_secs();
    for (rel, guard) in &staged.page_guards {
        guard.check(&local_path_for(&staged.local_root, rel)?, rel)?;
    }
    // A truncated or missing staged file must stop the batch before
    // publishing a move. Check the actual bytes again during each install.
    for download in &staged.downloads {
        download.check_staged()?;
    }
    // A receiving device moves the whole directory, including local-only files.
    // Preflight every move before touching the first one. Downloads are then
    // checked against the original local hashes, now at the new location.
    let mut renames = Vec::new();
    let local_moves = std::mem::take(&mut staged.local_moves);
    for (from, to) in &local_moves {
        let source = local_path_for(&staged.local_root, from)?;
        let dest = local_path_for(&staged.local_root, to)?;
        if !source.is_dir() || dest.try_exists().map_err(|e| SyncError::Io(e.to_string()))? {
            return Err(SyncError::SafetyRefused("A page location changed during sync. Check the notebooks and sync again.".into()));
        }
        renames.push((from.as_str(), to.as_str(), source, dest));
    }
    // If the destination notebook, section or parent page is new, make
    // it visible before moving any pages into it. Otherwise a failed batch
    // can strand a page under an unmarked folder and lose its merge history.
    if !local_moves.is_empty() {
        let parents = drive::destination_markers(&local_moves);
        let mut markers: Vec<_> = staged
            .downloads
            .extract_if(.., |dl| dl.expected_local_sha256.is_none() && !dl.force_conflict_copy && parents.contains(&dl.rel_path))
            .collect();
        markers.sort_by_key(|dl| dl.rel_path.matches('/').count());
        apply_downloads(&mut staged, markers, now, &mut changed)?;
    }
    for (from, to, source, dest) in renames {
        drive::check_ancestors(&staged.local_root, &staged.page_guards, &format!("{from}/_node.toml"))?;
        drive::check_ancestors(&staged.local_root, &staged.page_guards, to)?;
        if dest.try_exists().map_err(|e| SyncError::Io(e.to_string()))? {
            return Err(SyncError::SafetyRefused("A moved page's destination is occupied. Check the notebooks and sync again.".into()));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| SyncError::Io(format!("create destination for moved page: {e}")))?;
        }
        std::fs::rename(&source, &dest).map_err(|e| SyncError::Io(format!("move synced page: {e}")))?;
        drive::moved_guards(&mut staged.page_guards, from, to);
        changed(LocalChange::Moved(from, to));
    }
    let downloads = std::mem::take(&mut staged.downloads);
    apply_downloads(&mut staged, downloads, now, &mut changed)?;

    let local_trashes = std::mem::take(&mut staged.local_trashes);
    let mut trash_batch: Option<PathBuf> = None;
    for tr in local_trashes {
        let dest = local_path_for(&staged.local_root, &tr.rel_path)?;
        if dest.is_file()
            && let Ok((cur_sha, _)) = sha256_file(&dest)
            && cur_sha == tr.expected_local_sha256
        {
            let batch = match &trash_batch {
                Some(batch) => batch,
                None => trash_batch.insert(create_trash_batch(&staged.local_root, now)?),
            };
            let trash_dest = batch.join(&tr.rel_path);
            if let Some(parent) = trash_dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| SyncError::Io(format!("create sync-trash dir {}: {e}", parent.display())))?;
            }
            if std::fs::rename(&dest, &trash_dest).is_err() {
                std::fs::copy(&dest, &trash_dest).map_err(|e| SyncError::Io(format!("backup {} to sync-trash: {e}", dest.display())))?;
                std::fs::remove_file(&dest).map_err(|e| SyncError::Io(format!("remove {} after sync-trash backup: {e}", dest.display())))?;
            }
            staged.manifest_entries.remove(&tr.rel_path);
            changed(LocalChange::Trashed(&tr.rel_path));
            staged.report.trashed_local.push(tr.rel_path);
        }
    }

    staged.report.moved_local = local_moves;
    staged.report.finished_unix_secs = unix_now_secs();
    save_manifest(&staged.manifest_path, &staged.target_key, &staged.manifest_entries, &staged.manifest_page_ids, &staged.omitted_folders)?;
    SyncConfig::record_last_sync(settings, &staged.report);
    Ok(std::mem::take(&mut staged.report))
}

fn apply_downloads(
    staged: &mut StagedSync,
    downloads: Vec<StagedDownload>,
    now: u64,
    changed: &mut impl FnMut(LocalChange<'_>),
) -> Result<(), SyncError> {
    for dl in downloads {
        let check_location = || drive::check_ancestors(&staged.local_root, &staged.page_guards, &dl.rel_path);
        check_location()?;
        let dest = local_path_for(&staged.local_root, &dl.rel_path)?;
        let current_sha = match std::fs::symlink_metadata(&dest) {
            Ok(meta) if meta.is_file() => Some(sha256_file(&dest)?.0),
            Ok(_) => {
                return Err(SyncError::SafetyRefused(format!(
                    "An item is blocking the download at {}. Move it out of the way, then sync again.",
                    dl.rel_path
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(SyncError::Io(format!("inspect download destination {}: {error}", dl.rel_path))),
        };
        let concurrent_change = current_sha != dl.expected_local_sha256;

        if dl.force_conflict_copy || concurrent_change {
            // If the file was deleted locally mid-sync while remote modified it, modify beats delete:
            // write the remote revision directly to `dest` instead of stranding a `.conflict-*` orphan.
            if current_sha.is_none() && !dl.force_conflict_copy {
                write_staged_to_dest(&dl, &dest, current_sha.as_deref(), &check_location)?;
                staged.installed(&dl, changed);
                staged.manifest_entries.insert(
                    dl.rel_path.clone(),
                    ManifestEntry {
                        local_sha256: dl.downloaded_sha256,
                        local_size: dl.downloaded_size,
                        remote_id: dl.remote_id,
                        remote_fingerprint: dl.remote_fingerprint,
                        synced_unix_secs: now,
                    },
                );
                staged.report.downloaded.push(dl.rel_path);
                continue;
            }
            if current_sha.as_deref() == Some(dl.downloaded_sha256.as_str()) {
                let _ = std::fs::remove_file(&dl.staged_file);
                staged.manifest_entries.insert(
                    dl.rel_path.clone(),
                    ManifestEntry {
                        local_sha256: dl.downloaded_sha256,
                        local_size: dl.downloaded_size,
                        remote_id: dl.remote_id,
                        remote_fingerprint: dl.remote_fingerprint,
                        synced_unix_secs: now,
                    },
                );
                continue;
            }
            let conflict_rel = keep_conflict(&staged.local_root, &dl, now, &check_location)?;
            changed(LocalChange::Conflict(&conflict_rel));
            staged.report.conflicts.push(conflict_rel);
            // Record the remote fingerprint we just materialized into `.conflict-<ts>` while keeping
            // `local_sha256` at `expected_local_sha256`, so the next sync pass uploads the new local
            // edit cleanly instead of creating a duplicate conflict copy for this same remote version.
            let prev_local_sha = dl
                .expected_local_sha256
                .clone()
                .or_else(|| staged.manifest_entries.get(&dl.rel_path).map(|m| m.local_sha256.clone()))
                .unwrap_or_default();
            let prev_local_size = staged.manifest_entries.get(&dl.rel_path).map_or(0, |m| m.local_size);
            staged.manifest_entries.insert(
                dl.rel_path.clone(),
                ManifestEntry {
                    local_sha256: prev_local_sha,
                    local_size: prev_local_size,
                    remote_id: dl.remote_id,
                    remote_fingerprint: dl.remote_fingerprint,
                    synced_unix_secs: now,
                },
            );
            continue;
        }

        write_staged_to_dest(&dl, &dest, current_sha.as_deref(), &check_location)?;
        staged.installed(&dl, changed);
        staged.manifest_entries.insert(
            dl.rel_path.clone(),
            ManifestEntry {
                local_sha256: dl.downloaded_sha256,
                local_size: dl.downloaded_size,
                remote_id: dl.remote_id,
                remote_fingerprint: dl.remote_fingerprint,
                synced_unix_secs: now,
            },
        );
        staged.report.downloaded.push(dl.rel_path);
    }
    Ok(())
}

fn create_trash_batch(local_root: &Path, now: u64) -> Result<PathBuf, SyncError> {
    let root = private_sync_dir(local_root, TRASH_DIR_NAME)?;
    for suffix in 0..10_000 {
        let name = if suffix == 0 { now.to_string() } else { format!("{now}-{suffix}") };
        let path = root.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(SyncError::Io(format!("create sync-trash batch {}: {e}", path.display()))),
        }
    }
    Err(SyncError::Io(format!("could not allocate a sync-trash batch in {}", root.display())))
}

fn private_sync_dir(local_root: &Path, name: &str) -> Result<PathBuf, SyncError> {
    std::fs::create_dir_all(local_root).map_err(|e| SyncError::Io(format!("create notebooks folder {}: {e}", local_root.display())))?;
    let dir = local_root.join(name);
    match std::fs::create_dir(&dir) {
        Ok(()) => Ok(dir),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let meta = std::fs::symlink_metadata(&dir).map_err(|e| SyncError::Io(format!("inspect sync folder {}: {e}", dir.display())))?;
            if !meta.is_dir() {
                return Err(SyncError::SafetyRefused(format!("the sync folder must be a regular directory: {}", dir.display())));
            }
            Ok(dir)
        }
        Err(e) => Err(SyncError::Io(format!("create sync folder {}: {e}", dir.display()))),
    }
}

pub fn run_sync_blocking(
    local_root: &Path,
    settings: &Settings,
    config: &mut SyncConfig,
    http: &dyn SyncHttpClient,
    secrets: &dyn SecretStore,
    cancel: Option<&AtomicBool>,
) -> Result<SyncReport, SyncError> {
    let staged = stage_sync(local_root, settings, config, http, secrets, cancel)?;
    if let Some(id) = staged.discovered_drive_id {
        config.drive_id = Some(id);
        let _ = config.save(settings);
    }
    apply_staged_sync(staged, settings)
}

fn local_path_for(local_root: &Path, rel_path: &str) -> Result<PathBuf, SyncError> {
    if is_excluded_rel_path(rel_path) {
        return Err(SyncError::SafetyRefused(format!("refused unsafe relative sync path: {rel_path}")));
    }
    let mut out = local_root.to_path_buf();
    for seg in rel_path.split('/') {
        out.push(seg);
        match std::fs::symlink_metadata(&out) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(SyncError::SafetyRefused(format!("refused sync through a symbolic link: {}", out.display())));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(SyncError::Io(format!("inspect sync path {}: {e}", out.display()))),
        }
    }
    Ok(out)
}

fn conflict_rel_path(rel_path: &str, ts: u64, suffix: Option<usize>) -> String {
    let (dir, name) = match rel_path.rsplit_once('/') {
        Some((d, n)) => (Some(d), n),
        None => (None, rel_path),
    };
    let tag = match suffix {
        Some(n) => format!("conflict-{ts}-{n}"),
        None => format!("conflict-{ts}"),
    };
    let conflict_name = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}.{tag}.{ext}"),
        _ => format!("{name}.{tag}"),
    };
    match dir {
        Some(d) => format!("{d}/{conflict_name}"),
        None => conflict_name,
    }
}

// Apply may have installed the conflict before a later write or checkpoint failed.
// Reuse the exact remote revision on retry, even if the timestamp has changed.
fn existing_conflict_copy(dest: &Path, download: &StagedDownload) -> Option<String> {
    let original = dest.file_name()?.to_str()?;
    let entries = std::fs::read_dir(dest.parent()?).ok()?;
    let sibling = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if crate::conflicts::original_name(&name).as_deref() != Some(original) || !entry.file_type().ok()?.is_file() {
                return None;
            }
            if entry.metadata().ok()?.len() == download.downloaded_size && sha256_file(&entry.path()).ok()?.0 == download.downloaded_sha256 {
                Some(name)
            } else {
                None
            }
        })
        .min()?;
    Some(match download.rel_path.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{sibling}"),
        None => sibling,
    })
}

fn keep_conflict(root: &Path, download: &StagedDownload, now: u64, check_location: &dyn Fn() -> Result<(), SyncError>) -> Result<String, SyncError> {
    let dest = local_path_for(root, &download.rel_path)?;
    if let Some(rel) = existing_conflict_copy(&dest, download) {
        return Ok(rel);
    }
    let (rel, copy) = unique_conflict_dest(root, &download.rel_path, now)?;
    write_staged_to_dest(download, &copy, None, check_location)?;
    Ok(rel)
}

/// Allocates a conflict copy path under `local_root` that does not collide with any existing file,
/// guaranteeing an earlier conflict copy is never overwritten within the same timestamp second.
fn unique_conflict_dest(local_root: &Path, rel_path: &str, ts: u64) -> Result<(String, PathBuf), SyncError> {
    for attempt in 0usize..10_000 {
        let suffix = if attempt == 0 { None } else { Some(attempt + 1) };
        let rel = conflict_rel_path(rel_path, ts, suffix);
        let dest = local_path_for(local_root, &rel)?;
        if !dest.exists() {
            return Ok((rel, dest));
        }
    }
    Err(SyncError::Io(format!("could not allocate unique conflict filename for {rel_path}")))
}

impl StagedDownload {
    fn notify_installed(&self, changed: &mut impl FnMut(LocalChange<'_>)) {
        changed(LocalChange::Installed(&self.rel_path));
        // A conflict first created on another device arrives as an ordinary
        // download. Surface it for review without counting a new conflict.
        if self.rel_path.rsplit('/').next().and_then(crate::conflicts::original_name).is_some() {
            changed(LocalChange::Conflict(&self.rel_path));
        }
    }

    fn damaged(&self) -> SyncError {
        SyncError::SafetyRefused(format!("The download of {} changed or was interrupted. Sync again to download a fresh copy.", self.rel_path))
    }

    fn check_staged(&self) -> Result<(), SyncError> {
        if !std::fs::symlink_metadata(&self.staged_file).is_ok_and(|m| m.is_file() && m.len() == self.downloaded_size) {
            return Err(self.damaged());
        }
        Ok(())
    }

    /// Check the exact bytes that are about to be published, without a
    /// second read of large attachments or trusting the name of a part file.
    fn copy_verified(&self, out: &mut impl io::Write) -> Result<(), SyncError> {
        self.check_staged()?;
        let mut file = File::open(&self.staged_file).map_err(|_| self.damaged())?;
        crate::recovery::copy_checked(&mut file, out, self.downloaded_size, &self.downloaded_sha256, "Download checksum mismatch").map_err(|error| {
            if error.kind() == io::ErrorKind::InvalidData { self.damaged() } else { SyncError::Io(format!("write {}: {error}", self.rel_path)) }
        })
    }
}

fn check_install_target(dest: &Path, expected: Option<&str>) -> Result<(), SyncError> {
    // Recheck after streaming a large payload. An edit arriving during that
    // copy is still a local edit, not permission to overwrite the new bytes.
    let same = match std::fs::symlink_metadata(dest) {
        Ok(meta) if meta.is_file() && expected.is_some() => Some(sha256_file(dest)?.0.as_str()) == expected,
        Err(e) if e.kind() == io::ErrorKind::NotFound => expected.is_none(),
        _ => false,
    };
    if same {
        Ok(())
    } else {
        Err(SyncError::SafetyRefused(format!("The file at {} changed during the download. Sync again to keep both versions.", dest.display())))
    }
}

fn write_staged_to_dest(
    download: &StagedDownload,
    dest: &Path,
    expected: Option<&str>,
    check_location: &dyn Fn() -> Result<(), SyncError>,
) -> Result<(), SyncError> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| SyncError::Io(format!("create {}: {e}", parent.display())))?;
    }
    let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let in_assets = download.rel_path.split('/').any(|p| p.eq_ignore_ascii_case("assets"));
    let index = matches!(name, "index.md" | "index.html");
    let drawing = name.ends_with(".svg")
        && crate::conflicts::original_name(name).is_none()
        && dest.parent().and_then(nocturne_store::tree::page_file).is_some();
    if !in_assets && (index || drawing) {
        // Store checkpoints cover editable ink too. A damaged page must
        // never fall through to a raw binary replacement.
        if download.downloaded_size > nocturne_store::page::MAX_PAGE_BYTES as u64 {
            return Err(SyncError::SafetyRefused(format!("{} exceeds the page size limit.", download.rel_path)));
        }
        let mut data = Vec::new();
        download.copy_verified(&mut data)?;
        let text = std::str::from_utf8(&data).map_err(|_| download.damaged())?;
        if text.contains('\0') {
            return Err(download.damaged());
        }
        nocturne_store::page::write_synced_text(dest, text, || {
            check_install_target(dest, expected)
                .and_then(|()| check_location())
                .map_err(|error| nocturne_store::StoreError::invalid(error.to_string()))
        })
        .map_err(|error| match error {
            nocturne_store::StoreError::Invalid(reason) => SyncError::SafetyRefused(reason),
            other => SyncError::Io(other.to_string()),
        })?;
    } else {
        let tmp = dest.with_file_name(format!(".nocturne-{}.tmp-write", new_id()));
        let mut out =
            OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| SyncError::Io(format!("create {}: {e}", tmp.display())))?;
        let result = (|| -> Result<(), SyncError> {
            download.copy_verified(&mut out)?;
            if expected.is_some() {
                let permissions = std::fs::symlink_metadata(dest).map_err(|e| SyncError::Io(e.to_string()))?.permissions();
                out.set_permissions(permissions).map_err(|e| SyncError::Io(format!("preserve permissions on {}: {e}", dest.display())))?;
            }
            out.sync_all().map_err(|e| SyncError::Io(format!("flush {}: {e}", tmp.display())))?;
            drop(out);
            check_install_target(dest, expected)?;
            check_location()?;
            std::fs::rename(&tmp, dest).map_err(|e| SyncError::Io(format!("replace {}: {e}", dest.display())))?;
            if let Some(parent) = dest.parent() {
                nocturne_store::page::sync_directory(parent).map_err(|e| SyncError::Io(e.to_string()))?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
            return result;
        }
    }
    let _ = std::fs::remove_file(&download.staged_file);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_download_install_leaves_the_staged_file_available_for_retry() {
        let temp = nocturne_store::testing::TempDir::new("download-install-retry");
        let staged = temp.path().join("download");
        let dest = temp.path().join("photo.jpg");
        std::fs::write(&staged, [1, 2, 255]).expect("downloaded file");
        std::fs::create_dir(&dest).expect("a directory occupies the destination");
        let download = StagedDownload {
            rel_path: "photo.jpg".into(),
            staged_file: staged.clone(),
            expected_local_sha256: None,
            downloaded_sha256: sha256_bytes(&[1, 2, 255]),
            downloaded_size: 3,
            remote_id: 0,
            remote_fingerprint: String::new(),
            force_conflict_copy: false,
        };
        assert!(write_staged_to_dest(&download, &dest, None, &|| Ok(())).is_err());
        assert!(dest.is_dir());
        assert_eq!(std::fs::read(&staged).expect("preserved staged download"), [1, 2, 255]);
        assert_eq!(std::fs::read_dir(temp.path()).expect("no temporary duplicate").count(), 2);

        std::fs::remove_dir(&dest).expect("free destination");
        write_staged_to_dest(&download, &dest, None, &|| Ok(())).expect("retry install");
        assert_eq!(std::fs::read(&dest).expect("installed download"), [1, 2, 255]);
        assert!(!staged.exists());
    }

    #[test]
    fn pending_restore_blocks_kdrive_before_network() {
        let temp = nocturne_store::testing::TempDir::new("kdrive-pending-restore");
        let root = temp.path().join("notebooks");
        let page = root.join("book/section/page");
        std::fs::create_dir_all(page.join(".nocturne")).expect("page history");
        std::fs::write(page.join(".nocturne/restore.toml"), "backup = \"00000000000000000001\"\n").expect("journal");
        let settings = Settings::at(temp.path().join("settings.toml"));
        let http = crate::sync::UnsupportedSyncClient::new("network not available");
        let secrets = crate::sync::UnsupportedSecretStore::new("secrets not available");
        let result = stage_sync(&root, &settings, &SyncConfig::default(), &http, &secrets, None);
        assert!(matches!(result, Err(SyncError::SafetyRefused(ref message)) if message.contains("Open the page")));
        std::fs::remove_file(page.join(".nocturne/restore.toml")).expect("clear journal");
        assert!(matches!(stage_sync(&root, &settings, &SyncConfig::default(), &http, &secrets, None), Err(SyncError::Unsupported(_))));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_sync_storage_is_left_untouched() {
        let t = nocturne_store::testing::TempDir::new("sync-linked-storage");
        let root = t.path().join("notebooks");
        let elsewhere = t.path().join("elsewhere");
        std::fs::create_dir(&root).expect("notebooks folder");
        let other_stage = elsewhere.join("locked-run-00000000000000000001");
        std::fs::create_dir_all(&other_stage).expect("other staging directory");
        std::fs::write(other_stage.join("item.part"), "another run's download").expect("other staged file");
        std::os::unix::fs::symlink(&elsewhere, root.join(STAGE_DIR_NAME)).expect("linked staging folder");
        std::os::unix::fs::symlink(&elsewhere, root.join(TRASH_DIR_NAME)).expect("linked trash folder");

        assert!(matches!(SyncStage::acquire(&root), Err(SyncError::SafetyRefused(_))));
        assert!(matches!(create_trash_batch(&root, 1_700_000_100), Err(SyncError::SafetyRefused(_))));
        assert_eq!(std::fs::read_to_string(other_stage.join("item.part")).expect("outside staged file"), "another run's download");
        assert_eq!(std::fs::read_dir(&elsewhere).expect("outside folder").count(), 1);

        let stage_dir = root.join(STAGE_DIR_NAME);
        std::fs::remove_file(&stage_dir).expect("remove linked stage folder");
        std::fs::create_dir(&stage_dir).expect("ordinary stage folder");
        std::os::unix::fs::symlink(other_stage.join("item.part"), stage_dir.join(".lock")).expect("linked lock file");
        assert!(matches!(SyncStage::acquire(&root), Err(SyncError::SafetyRefused(_))));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_is_not_a_local_sync_destination() {
        let t = nocturne_store::testing::TempDir::new("sync-linked-destination");
        let root = t.path().join("notebooks");
        let elsewhere = t.path().join("elsewhere");
        std::fs::create_dir(&root).expect("notebooks folder");
        std::fs::create_dir(&elsewhere).expect("folder outside the notebooks");
        std::os::unix::fs::symlink(&elsewhere, root.join("linked")).expect("link to other folder");

        assert!(matches!(local_path_for(&root, "linked/index.md"), Err(SyncError::SafetyRefused(_))));
        assert_eq!(local_path_for(&root, "new/index.md").expect("ordinary path"), root.join("new/index.md"));
    }

    #[test]
    fn trash_batches_created_in_the_same_second_keep_both_revisions() {
        let t = nocturne_store::testing::TempDir::new("sync-trash-batches");
        let first = create_trash_batch(t.path(), 1_700_000_100).expect("first trash batch").join("note.txt");
        std::fs::write(&first, "first revision").expect("first revision");
        let second = create_trash_batch(t.path(), 1_700_000_100).expect("second trash batch").join("note.txt");
        std::fs::write(&second, "second revision").expect("second revision");

        assert_eq!(std::fs::read_to_string(first).expect("first revision retained"), "first revision");
        assert_eq!(std::fs::read_to_string(second).expect("second revision retained"), "second revision");
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn more_than_50_recycled_files_trash_in_batches_without_resurrection_or_safety_refusal() {
        use crate::sync::UreqSyncClient;
        use nocturne_store::testing::TempDir;
        use std::io::{BufRead, BufReader, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::{Arc, Mutex};
        use std::thread;

        for propagate_deletes in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            let addr = listener.local_addr().expect("local addr");
            let stop = Arc::new(AtomicBool::new(false));
            let stop_srv = Arc::clone(&stop);
            let trashed_ids = Arc::new(Mutex::new(Vec::<u64>::new()));
            let trashed_srv = Arc::clone(&trashed_ids);
            let unexpected_calls = Arc::new(Mutex::new(Vec::<String>::new()));
            let unexpected_srv = Arc::clone(&unexpected_calls);

            let server = thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop_srv.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(mut stream) = stream else { break };
                    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                    let mut req_line = String::new();
                    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                        continue;
                    }
                    loop {
                        let mut hdr = String::new();
                        if reader.read_line(&mut hdr).unwrap_or(0) == 0 || hdr == "\r\n" || hdr == "\n" {
                            break;
                        }
                    }
                    let mut parts = req_line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    if method == "DELETE"
                        && let Some(id) = path.rsplit('/').next().and_then(|seg| seg.parse::<u64>().ok())
                    {
                        trashed_srv.lock().expect("lock").push(id);
                        let _ = stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
                    } else {
                        unexpected_srv.lock().expect("lock").push(req_line.trim().to_string());
                        let _ = stream.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    let _ = stream.flush();
                }
            });

            let tmp = TempDir::new(&format!("reconcile-recycled-batch-{propagate_deletes}"));
            let endpoint = format!("http://{addr}");
            let http = UreqSyncClient::new();
            let client = KDriveClient::new(&http, &endpoint, "test-token", None).expect("client");

            let kept_rel = "nb/_node.toml".to_string();
            let kept_sha = sha256_bytes(b"kind = \"notebook\"\n");
            let mut local_files = BTreeMap::new();
            local_files.insert(kept_rel.clone(), LocalEntry { sha256: kept_sha.clone(), size: 18, mtime_secs: 1_700_000_000 });

            let mut remote_files = BTreeMap::new();
            let mut baseline = BTreeMap::new();
            let kept_remote = RemoteEntry {
                id: 1,
                parent_id: 10,
                name: "_node.toml".into(),
                is_dir: false,
                size: 18,
                last_modified_at: 1_700_000_000,
                revised_at: 1_700_000_000,
                hash: Some("h-kept".into()),
                etag: None,
                visibility: None,
            };
            baseline.insert(
                kept_rel.clone(),
                ManifestEntry {
                    local_sha256: kept_sha,
                    local_size: 18,
                    remote_id: kept_remote.id,
                    remote_fingerprint: kept_remote.fingerprint(),
                    synced_unix_secs: 1_700_000_000,
                },
            );
            remote_files.insert(kept_rel.clone(), kept_remote);

            let total_recycled = 62usize;
            for i in 0..total_recycled {
                let rel = format!("nb/old-section/page-{i:02}/index.md");
                let id = 100 + i as u64;
                let remote = RemoteEntry {
                    id,
                    parent_id: 20,
                    name: "index.md".into(),
                    is_dir: false,
                    size: 12,
                    last_modified_at: 1_700_000_000,
                    revised_at: 1_700_000_000,
                    hash: Some(format!("h-{id}")),
                    etag: None,
                    visibility: None,
                };
                baseline.insert(
                    rel.clone(),
                    ManifestEntry {
                        local_sha256: format!("sha-{id}"),
                        local_size: 12,
                        remote_id: id,
                        remote_fingerprint: remote.fingerprint(),
                        synced_unix_secs: 1_700_000_000,
                    },
                );
                remote_files.insert(rel, remote);
            }

            let mut recycled_prefixes = BTreeSet::new();
            recycled_prefixes.insert("nb/old-section".to_string());
            let config = SyncConfig { propagate_deletes, ..SyncConfig::default() };

            // Pass 1: trashes the first 50, defers the remaining 12 without downloading or SafetyRefused.
            let stage_1 = SyncStage::acquire(tmp.path()).expect("stage 1");
            let staged_1 = stage_sync_into_dir(
                &client,
                7,
                None,
                10,
                "Nocturne".into(),
                tmp.path(),
                &local_files,
                &recycled_prefixes,
                &remote_files,
                BTreeMap::new(),
                tmp.path().join("manifest.json"),
                "key".into(),
                baseline.clone(),
                stage_1,
                1_700_000_100,
                &config,
                None,
            )
            .expect("pass 1 must succeed without SafetyRefused");

            assert_eq!(staged_1.report.trashed_remote.len(), 50, "propagate_deletes={propagate_deletes}");
            assert!(staged_1.downloads.is_empty(), "deferred recycled files must not be re-downloaded");
            assert!(staged_1.report.downloaded.is_empty());
            assert_eq!(staged_1.manifest_entries.len(), 1 + (total_recycled - 50));
            for rel in &staged_1.report.trashed_remote {
                assert!(!staged_1.manifest_entries.contains_key(rel));
                remote_files.remove(rel);
            }
            for (rel, entry) in &baseline {
                if !staged_1.report.trashed_remote.contains(rel) {
                    assert_eq!(staged_1.manifest_entries.get(rel), Some(entry), "deferred entry must keep its baseline");
                }
            }
            let next_baseline = staged_1.manifest_entries.clone();
            drop(staged_1);

            // Pass 2: trashes the remaining 12 deferred files cleanly.
            let stage_2 = SyncStage::acquire(tmp.path()).expect("stage 2");
            let staged_2 = stage_sync_into_dir(
                &client,
                7,
                None,
                10,
                "Nocturne".into(),
                tmp.path(),
                &local_files,
                &recycled_prefixes,
                &remote_files,
                BTreeMap::new(),
                tmp.path().join("manifest.json"),
                "key".into(),
                next_baseline,
                stage_2,
                1_700_000_200,
                &config,
                None,
            )
            .expect("pass 2 must succeed");

            assert_eq!(staged_2.report.trashed_remote.len(), total_recycled - 50);
            assert!(staged_2.downloads.is_empty());
            assert_eq!(staged_2.manifest_entries.len(), 1);
            assert!(staged_2.manifest_entries.contains_key(&kept_rel));

            stop.store(true, Ordering::Relaxed);
            let _ = TcpStream::connect(addr);
            let _ = server.join();

            assert_eq!(trashed_ids.lock().expect("lock").len(), total_recycled);
            assert!(unexpected_calls.lock().expect("lock").is_empty(), "no downloads should have been requested");
        }
    }
}
