//! Align page folders before the regular three-way file merge. A copy gets
//! new IDs. A move keeps the IDs of a page and all of its descendants.
use super::{Entry, ManifestEntry, SyncError, check_cancel, local_path_for, refused};
use crate::sync::manifest::LocalEntry;
use nocturne_formats::{frontmatter, html};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::AtomicBool;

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
    (parent.split('/').count() >= 3).then_some(parent)
}

// Read only the metadata prefix, including for large imported pages. IDs are never used as paths.
pub(super) fn read_note_id(path: &Path, rel: &str) -> Result<Option<String>, SyncError> {
    let mut prefix = Vec::new();
    File::open(path).and_then(|f| f.take(64 * 1024).read_to_end(&mut prefix)).map_err(super::io_err)?;
    let text = String::from_utf8_lossy(&prefix);
    let id = if rel.ends_with("/index.html") {
        html::meta(text.split("</head>").next().unwrap_or_default(), "nocturne:id")
    } else {
        frontmatter::value(&frontmatter::split_front(&text).0, "id")
    };
    Ok(id.filter(|v| !v.trim().is_empty()))
}

fn note_id(ids: &mut BTreeMap<String, Option<String>>, path: &Path, rel: &str) -> Result<(), SyncError> {
    if let Some(id) = read_note_id(path, rel)? {
        // Never guess which of two pages with ambiguous IDs to keep.
        ids.entry(id).and_modify(|v| *v = None).or_insert_with(|| Some(rel.to_owned()));
    }
    Ok(())
}

// A page can live in a section or under a parent page. A loose document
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

fn rekey<T>(files: &mut BTreeMap<String, T>, old: &str, new: &str, mut record: impl FnMut(&str, &str)) {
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
        || !local.keys().any(|k| page_path(k).is_some() && !remote.contains_key(k))
        || !remote.keys().any(|k| page_path(k).is_some() && !local.contains_key(k))
    {
        return Ok(moves);
    }
    let mut here = BTreeMap::new();
    let mut there = BTreeMap::new();
    for rel in local.keys().filter(|k| page_path(k).is_some()) {
        check_cancel(cancel)?;
        note_id(&mut here, &local_path_for(root, rel)?, rel)?;
    }
    for (rel, entry) in remote.iter().filter(|(k, _)| page_path(k).is_some()) {
        check_cancel(cancel)?;
        note_id(&mut there, &entry.path, rel)?;
    }
    let mut pairs = Vec::new();
    for (id, path) in &here {
        let (Some(a), Some(Some(b))) = (path, there.get(id)) else { continue };
        if a == b || remote.contains_key(a) || local.contains_key(b) {
            continue;
        }
        let (before, after, incoming) = match (baseline.contains_key(a), baseline.contains_key(b)) {
            (true, false) => (a, b, true),
            (false, true) => (b, a, false),
            _ => continue,
        };
        let (Some(from), Some(to)) = (page_path(before), page_path(after)) else { continue };
        let (here, there) = if incoming { (from, to) } else { (to, from) };
        if !has_files(baseline, to) && !has_files(local, there) && !has_files(remote, here) && in_notebook(local, here) && in_notebook(remote, there)
        {
            pairs.push((from, to, incoming, before, id));
        }
    }
    // Parents sort before their subpages. A single directory move handles the whole subtree.
    pairs.sort_unstable();
    for (from, to, incoming, before, id) in pairs {
        if !has_files(baseline, from) {
            continue;
        }
        if has_files(baseline, to) || (incoming && local_path_for(root, to)?.try_exists().map_err(super::io_err)?) {
            return Err(refused("A moved page's destination is already occupied. Check both folders before syncing."));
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

/// If an open page moved while a download was in flight, retry against
/// the new path before any old directories are recreated.
pub(super) fn guard_pages(local: &BTreeMap<String, LocalEntry>, moves: &Alignment, downloads: &[super::StagedDownload]) -> BTreeSet<String> {
    let mut guards = BTreeSet::new();
    for dl in downloads {
        for (i, _) in dl.rel_path.match_indices('/') {
            let dir = &dl.rel_path[..i];
            for index in ["index.html", "index.md"] {
                let key = format!("{dir}/{index}");
                if local.contains_key(&key) && page_path(&key).is_some() {
                    guards.insert(moves.sources.get(&key).cloned().unwrap_or(key));
                }
            }
        }
    }
    guards
}
