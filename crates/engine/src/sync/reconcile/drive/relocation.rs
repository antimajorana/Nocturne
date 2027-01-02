//! Align page folders before the regular three-way file merge. A copy gets
//! new IDs. A move keeps the IDs of a page and all of its descendants.
use super::{Entry, ManifestEntry, PageGuard, SyncError, check_cancel, local_path_for, refused};
use crate::sync::manifest::LocalEntry;
use nocturne_formats::{frontmatter, html};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub(super) const NOTE_ID_PREFIX: usize = 64 * 1024;

#[derive(Default)]
pub(super) struct Alignment {
    // When receiving a move, read local files under the original name until apply.
    pub sources: BTreeMap<String, String>,
    pub incoming: Vec<(String, String)>,
    pub incoming_guards: BTreeMap<String, String>,
    pub outgoing: Vec<(String, String)>,
}

pub(super) fn page_path(rel: &str) -> Option<&str> {
    let (parent, name) = rel.rsplit_once('/')?;
    if !matches!(name, "index.html" | "index.md") || parent.split('/').any(|p| p.eq_ignore_ascii_case("assets")) {
        return None;
    }
    // A notebook can contain pages directly, including recovered pages.
    // The notebook folder itself is never eligible for a page move.
    parent.contains('/').then_some(parent)
}

// Read only the metadata prefix, including for large imported pages. IDs are never used as paths.
pub(super) fn read_note_id(path: &Path, rel: &str) -> Result<Option<String>, SyncError> {
    let mut prefix = Vec::new();
    File::open(path).and_then(|f| f.take(NOTE_ID_PREFIX as u64).read_to_end(&mut prefix)).map_err(super::io_err)?;
    Ok(note_id_from_prefix(&prefix, rel))
}

pub(super) fn note_id_from_prefix(prefix: &[u8], rel: &str) -> Option<String> {
    let text = String::from_utf8_lossy(prefix);
    let id = if rel.ends_with("/index.html") {
        html::meta(text.split("</head>").next().unwrap_or_default(), "nocturne:id")
    } else {
        frontmatter::value(&frontmatter::split_front(&text).0, "id")
    };
    id.filter(|v| !v.trim().is_empty())
}

fn record_id(ids: &mut BTreeMap<String, Option<String>>, id: Option<String>, rel: &str) {
    if let Some(id) = id {
        // Never guess which of two pages with ambiguous IDs to keep.
        ids.entry(id).and_modify(|v| *v = None).or_insert_with(|| Some(rel.to_owned()));
    }
}

// A page can live in a notebook, a section or a parent page. A loose document
// somewhere else in the archive must never redirect a notebook folder.
fn in_notebook<T>(files: &BTreeMap<String, T>, dir: &str) -> bool {
    dir.match_indices('/').all(|(end, _)| {
        let parent = &dir[..end];
        ["_node.toml", "index.html", "index.md"].iter().any(|name| files.contains_key(&format!("{parent}/{name}")))
    })
}

fn has_files<T>(map: &BTreeMap<String, T>, dir: &str) -> bool {
    let prefix = format!("{dir}/");
    map.range(prefix.clone()..).next().is_some_and(|(key, _)| key.starts_with(&prefix))
}

pub(super) fn rekey<T>(files: &mut BTreeMap<String, T>, old: &str, new: &str, mut record: impl FnMut(&str, &str)) {
    let prefix = format!("{old}/");
    let keys: Vec<_> = files.range(prefix.clone()..).map(|(k, _)| k).take_while(|k| k.starts_with(&prefix)).cloned().collect();
    for key in keys {
        if let Some(entry) = files.remove(&key) {
            let next = format!("{new}/{}", &key[prefix.len()..]);
            record(&key, &next);
            files.insert(next, entry);
        }
    }
}

/// A previous apply can have moved a directory and failed to install a later
/// download. Reuse an unambiguous old baseline when both sides agree on the
/// page ID at the new path. Legacy manifests require one exact index match.
pub(super) fn recover_completed(
    root: &Path,
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, Entry>,
    baseline: &mut BTreeMap<String, ManifestEntry>,
    page_ids: &BTreeMap<String, String>,
    cancel: Option<&AtomicBool>,
) -> Result<bool, SyncError> {
    let mut prior_hashes = BTreeMap::new();
    let missing = |dir: &str| !has_files(local, dir) && !has_files(remote, dir);
    for (rel, entry) in baseline.iter() {
        check_cancel(cancel)?;
        let Some(dir) = page_path(rel) else { continue };
        if !local.contains_key(rel) && !remote.contains_key(rel) && missing(dir) {
            for hash in [&entry.local_sha256, &entry.remote_fingerprint] {
                prior_hashes
                    .entry(hash.as_str())
                    .and_modify(|candidate| {
                        if *candidate != Some(dir) {
                            *candidate = None;
                        }
                    })
                    .or_insert(Some(dir));
            }
        }
    }
    if prior_hashes.is_empty() {
        return Ok(false);
    }
    let mut prior_ids = BTreeMap::new();
    for (rel, id) in page_ids {
        check_cancel(cancel)?;
        if let Some(dir) = page_path(rel) {
            prior_ids.entry(id.as_str()).and_modify(|candidate| *candidate = None).or_insert(Some(dir));
        }
    }

    let mut confirmed = BTreeMap::new();
    for (rel, local_entry) in local {
        check_cancel(cancel)?;
        let (Some(dir), Some(remote_entry)) = (page_path(rel), remote.get(rel)) else { continue };
        let Some(remote_id) = remote_entry.note_id.as_deref() else { continue };
        let previous_dir = match prior_ids.get(remote_id) {
            Some(Some(dir)) if missing(dir) => *dir,
            Some(_) => continue,
            None => match (prior_hashes.get(local_entry.sha256.as_str()), prior_hashes.get(remote_entry.hash.as_str())) {
                (Some(Some(a)), Some(Some(b))) if a == b => *a,
                (Some(Some(a)), None) | (None, Some(Some(a))) => *a,
                _ => continue,
            },
        };
        if has_files(baseline, dir) || !in_notebook(remote, dir) {
            continue;
        }
        // Older versions renamed pages before installing newly created
        // parents. An interruption can leave those markers absent locally.
        // Require an explicit, unique checkpoint ID under a known notebook
        // in that case, never the legacy hash-only fallback.
        if !(in_notebook(local, dir) || prior_ids.contains_key(remote_id) && in_notebook(baseline, previous_dir)) {
            continue;
        }
        if read_note_id(&local_path_for(root, rel)?, rel)?.as_deref() == Some(remote_id) {
            confirmed.entry(previous_dir.to_owned()).and_modify(|candidate| *candidate = None).or_insert(Some(dir));
        }
    }

    // Infer only one unambiguous destination. Descendants that followed a
    // proven parent are covered by its prefix unless they moved elsewhere.
    let mut pairs: Vec<_> = confirmed.into_iter().filter_map(|(old, current)| current.map(|dir| (old, dir))).collect();
    let covered: BTreeMap<_, _> = pairs.iter().map(|(old, current)| (old.clone(), *current)).collect();
    pairs.retain(|(old, current)| {
        !old.match_indices('/')
            .rev()
            .find_map(|(i, _)| covered.get(&old[..i]).map(|parent| (*parent, i)))
            .is_some_and(|(parent, i)| current.strip_prefix(parent) == Some(&old[i..]))
    });
    pairs.sort_unstable_by_key(|(old, _)| Reverse(old.matches('/').count()));
    let mut changed = false;
    for (old, current) in pairs {
        if !has_files(baseline, current) {
            rekey(baseline, &old, current, |_, _| {});
            changed = true;
        }
    }
    Ok(changed)
}

/// A move requires one shared, previously synchronized page path and one new
/// path, with the same unique ID. First sync, deletions and copies stay file merges.
pub(super) fn align(
    root: &Path,
    local: &mut BTreeMap<String, LocalEntry>,
    remote: &mut BTreeMap<String, Entry>,
    baseline: &mut BTreeMap<String, ManifestEntry>,
    cancel: Option<&AtomicBool>,
) -> Result<Alignment, SyncError> {
    let mut moves = Alignment::default();
    if baseline.is_empty()
        || (!local.keys().any(|k| page_path(k).is_some() && !remote.contains_key(k))
            && !remote.keys().any(|k| page_path(k).is_some() && !local.contains_key(k)))
    {
        return Ok(moves);
    }
    let mut here = BTreeMap::new();
    let mut there = BTreeMap::new();
    for rel in local.keys().filter(|k| page_path(k).is_some()) {
        check_cancel(cancel)?;
        record_id(&mut here, read_note_id(&local_path_for(root, rel)?, rel)?, rel);
    }
    for (rel, entry) in remote.iter().filter(|(k, _)| page_path(k).is_some()) {
        check_cancel(cancel)?;
        record_id(&mut there, entry.note_id.clone(), rel);
    }
    let mut pairs = Vec::new();
    for (id, path) in &here {
        let (Some(a), Some(Some(b))) = (path, there.get(id)) else { continue };
        let (Some(local_dir), Some(remote_dir)) = (page_path(a), page_path(b)) else { continue };
        if local_dir == remote_dir || !in_notebook(local, local_dir) || !in_notebook(remote, remote_dir) {
            continue;
        }
        let unresolved = || {
            refused(&format!(
                "The same page is in different locations: {local_dir} on this device and {remote_dir} in Drive. Move the local page to the notebook location shown for Drive, then sync again."
            ))
        };
        let (before, after, incoming) = match (baseline.contains_key(a), baseline.contains_key(b)) {
            (true, false) => (a, b, true),
            (false, true) => (b, a, false),
            _ => return Err(unresolved()),
        };
        let (Some(from), Some(to)) = (page_path(before), page_path(after)) else { continue };
        if has_files(baseline, to) || has_files(local, remote_dir) || has_files(remote, local_dir) {
            return Err(refused(&format!(
                "A page move overlaps existing files at {from} or {to}. Check both locations for other pages or attachments, move those items to separate folders, then sync again."
            )));
        }
        pairs.push((from, to, incoming, before, id));
    }
    // Omit subpages that follow their parent to the corresponding location.
    pairs.sort_unstable();
    let mut roots: BTreeMap<&str, (&str, bool)> = BTreeMap::new();
    pairs.retain(|&(from, to, incoming, _, _)| {
        let parent = from.match_indices('/').rev().find_map(|(i, _)| roots.get(&from[..i]).map(|&(parent_to, direction)| (parent_to, i, direction)));
        if parent.is_some_and(|(parent_to, i, direction)| direction == incoming && to.strip_prefix(parent_to) == Some(&from[i..])) {
            return false;
        }
        roots.insert(from, (to, incoming));
        true
    });
    let destinations: BTreeSet<_> = pairs.iter().map(|&(_, to, _, _, _)| to).collect();
    for &(_, to, _, _, _) in &pairs {
        if to.match_indices('/').any(|(i, _)| roots.contains_key(&to[..i]) || destinations.contains(&to[..i])) {
            return Err(refused("Some page moves have overlapping paths. Undo those moves, then move and sync each page separately."));
        }
    }
    // A subpage moved elsewhere must leave before the parent directory moves.
    pairs.sort_unstable_by_key(|&(from, _, _, _, _)| (Reverse(from.matches('/').count()), from));
    for (from, to, incoming, before, id) in pairs {
        if has_files(baseline, to) || (incoming && local_path_for(root, to)?.try_exists().map_err(super::io_err)?) {
            return Err(refused(&format!("The moved page's destination at {to} is occupied. Move the item using that location, then sync again.")));
        }
        if incoming {
            moves.incoming_guards.insert(before.clone(), id.clone());
            rekey(local, from, to, |key, next| {
                moves.sources.insert(next.to_owned(), key.to_owned());
            });
            moves.incoming.push((from.to_owned(), to.to_owned()));
        } else {
            rekey(remote, from, to, |_, _| {});
            moves.outgoing.push((from.to_owned(), to.to_owned()));
        }
        rekey(baseline, from, to, |_, _| {});
    }
    Ok(moves)
}

pub(super) const MARKERS: [&str; 3] = ["index.html", "index.md", "_node.toml"];

/// A local section cannot absorb a remote page or vice versa, even when
/// there is no shared filename. A legacy page can also have _node.toml,
/// but only with the same page ID and kind as the content file.
pub(super) fn guard_node_kinds(
    root: &Path,
    all: &BTreeSet<String>,
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, Entry>,
    moves: &Alignment,
    cancel: Option<&AtomicBool>,
) -> Result<(), SyncError> {
    for index in all {
        let Some((dir, "index.md" | "index.html")) = index.rsplit_once('/') else { continue };
        if dir.split('/').any(|p| p.eq_ignore_ascii_case("assets")) {
            continue;
        }
        check_cancel(cancel)?;
        let metadata = format!("{dir}/_node.toml");
        if (!local.contains_key(&metadata) && !remote.contains_key(&metadata)) || (!local.contains_key(index) && !remote.contains_key(index)) {
            continue;
        }
        let collision = || refused(&format!("A page and a different folder use {dir}. Move one to a different location before syncing again."));
        let id = if let Some(entry) = remote.get(index) {
            entry.note_id.clone()
        } else {
            let source = moves.sources.get(index).unwrap_or(index);
            read_note_id(&local_path_for(root, source)?, source)?
        };
        let expected = Some((nocturne_model::NodeKind::Page, id.ok_or_else(collision)?));
        if local.contains_key(&metadata) {
            let source = moves.sources.get(&metadata).unwrap_or(&metadata);
            if super::purge::folder_identity(&local_path_for(root, source)?)? != expected {
                return Err(collision());
            }
        }
        if let Some(shared) = remote.get(&metadata)
            && super::purge::folder_identity(&shared.path)? != expected
        {
            return Err(collision());
        }
    }
    Ok(())
}

/// Track all three markers of each affected node. A page or section created
/// after staging can occupy the path even when every incoming name is free.
pub(super) fn guard_pages(
    root: &Path,
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, Entry>,
    moves: &Alignment,
    downloads: &[super::StagedDownload],
) -> Result<BTreeMap<String, PageGuard>, SyncError> {
    let mut guards: BTreeMap<_, _> = moves.incoming_guards.iter().map(|(key, id)| (key.clone(), PageGuard::Existing(id.clone()))).collect();
    let mut dirs = BTreeSet::new();
    let downloads = downloads.iter().map(|dl| &dl.rel_path);
    for rel in downloads.chain(moves.incoming.iter().flat_map(|(from, to)| [from, to])) {
        for (i, _) in rel.match_indices('/') {
            let dir = &rel[..i];
            if dir.rsplit('/').next().is_some_and(|part| part.eq_ignore_ascii_case("assets")) {
                break;
            }
            dirs.insert(dir);
        }
    }
    // A rename can move a whole subtree without downloading any files.
    dirs.extend(moves.incoming.iter().map(|(_, to)| to.as_str()));
    for dir in dirs {
        let keys = MARKERS.map(|marker| format!("{dir}/{marker}"));
        if !keys.iter().any(|key| local.contains_key(key) || remote.contains_key(key)) {
            continue;
        }
        // A loose index at the library's top level is an ordinary file.
        // Preserve the usual concurrent-edit conflict rules for loose files.
        let metadata = format!("{dir}/_node.toml");
        let loose = !dir.contains('/') && !local.contains_key(&metadata) && !remote.contains_key(&metadata);
        let original = keys.iter().find_map(|key| moves.sources.get(key)?.rsplit_once('/').map(|(before, _)| before)).unwrap_or(dir);
        for (marker, key) in MARKERS.into_iter().zip(keys) {
            let source = format!("{original}/{marker}");
            if (loose && marker != "_node.toml") || guards.contains_key(&source) {
                continue;
            }
            let mut guard = PageGuard::Marker(local.get(&key).map(|file| file.sha256.clone()));
            if local.contains_key(&key)
                && page_path(&key).is_some()
                && let Some(id) = read_note_id(&local_path_for(root, &source)?, &source)?
            {
                guard = PageGuard::Existing(id);
            }
            guards.insert(source, guard);
        }
    }
    Ok(guards)
}
