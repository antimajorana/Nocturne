//! Local, verified notebook snapshots. Backups never participate in sync.
use nocturne_formats::{frontmatter, html};
use nocturne_model::{NodeKind, PageFormat, id::new_id, kv, time::iso_now};
use nocturne_store::tree;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_MANIFEST: u64 = 32 * 1024 * 1024;
const INDEX: &str = ".nocturne-backup.json";

mod items;
pub use items::{BackupContents, BackupItem, inspect_backup, restore_item};

#[derive(Clone, Debug)]
pub struct Backup {
    pub id: String,
    pub bytes: u64,
    pub automatic: bool,
    pub created: String,
    pub problem: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Record {
    size: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
struct Index {
    version: u32,
    id: String,
    created: String,
    automatic: bool,
    files: BTreeMap<String, Record>,
}
fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}
fn zip_err(e: impl std::fmt::Display) -> io::Error {
    bad(format!("backup archive: {e}"))
}
fn valid_id(id: &str) -> bool {
    id.len() == 20 && id.bytes().all(|c| c.is_ascii_hexdigit())
}
fn notebook(root: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(root)?.file_type().is_dir() {
        return Err(bad("Select a notebook folder"));
    }
    let meta = fs::symlink_metadata(root.join("_node.toml"))?;
    if !meta.file_type().is_file() || meta.len() > 1024 * 1024 || !tree::read_node(root).is_some_and(|n| n.kind == NodeKind::Notebook) {
        return Err(bad("Select a notebook folder with valid metadata"));
    }
    Ok(())
}
fn backup_dir(root: &Path, create: bool) -> io::Result<PathBuf> {
    notebook(root)?;
    let mut path = root.to_path_buf();
    for component in [".nocturne", "backups"] {
        path.push(component);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_dir() => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && !create => return Ok(path),
            Ok(_) => return Err(bad("Backup directory is not a real directory")),
            Err(e) => return Err(e),
        }
    }
    Ok(path)
}
fn excluded(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    name.starts_with('.') || n.ends_with(".tmp") || n.ends_with(".tmp-write") || n.ends_with(".tmp-secret") || n == "thumbs.db" || n == "desktop.ini"
}
fn safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && rel.len() <= 4096
        && !rel.contains(['\\', ':'])
        && !rel.chars().any(char::is_control)
        && rel.split('/').count() <= 128
        && rel.split('/').all(|s| {
            !s.is_empty()
                && !nocturne_model::names::is_reserved_name(s.split('.').next().unwrap_or("").trim_end())
                && !excluded(s)
                && !s.ends_with([' ', '.'])
                && !s.contains(['<', '>', '"', '|', '?', '*'])
        })
}
fn file_hash(path: &Path) -> io::Result<Record> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(bad("A notebook file changed during backup"));
    }
    let mut f = File::open(path)?;
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).ok_or_else(|| bad("Backup too large"))?;
        if size > MAX_BYTES {
            return Err(bad("Backup exceeds 2 GiB"));
        }
        hash.update(&buf[..n]);
    }
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(bad("A notebook file changed during backup"));
    }
    Ok(Record { size, sha256: format!("{:x}", hash.finalize()) })
}
/// A restore journal means page and ink may be between revisions. Never copy
/// or synchronize that state without first completing its rollback.
pub(crate) fn guard_page_restore(dir: &Path) -> io::Result<()> {
    let history = dir.join(".nocturne");
    match fs::symlink_metadata(&history) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(bad(format!("Cannot inspect page recovery at {}. Open the page to finish recovery, then try again.", dir.display())));
        }
        Ok(_) => {}
    }
    match fs::symlink_metadata(history.join("restore.toml")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(bad(format!("A page restore is unfinished at {}. Open the page to finish recovery, then try again.", dir.display()))),
    }
}
fn scan(root: &Path) -> io::Result<BTreeMap<String, Record>> {
    let mut files = BTreeMap::new();
    let mut stack = vec![(String::new(), root.to_path_buf())];
    let mut total = 0u64;
    while let Some((prefix, dir)) = stack.pop() {
        guard_page_restore(&dir)?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| bad("Notebook has a non-Unicode name"))?;
            if excluded(&name) {
                continue;
            }
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            if !safe_rel(&rel) {
                return Err(bad("Notebook contains an unsupported file name"));
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push((rel, entry.path()));
            } else if kind.is_file() {
                let record = file_hash(&entry.path())?;
                total = total.saturating_add(record.size);
                if total > MAX_BYTES || files.len() >= MAX_ENTRIES {
                    return Err(bad("Notebook exceeds backup limits"));
                }
                files.insert(rel, record);
            }
        }
    }
    if !files.contains_key("_node.toml") {
        return Err(bad("Notebook metadata missing"));
    }
    Ok(files)
}
fn archive_path(dir: &Path, id: &str) -> io::Result<PathBuf> {
    if !valid_id(id) {
        return Err(bad("Invalid backup ID"));
    }
    Ok(dir.join(format!("{id}.zip")))
}
// Limit the actual decompressed bytes, even if a damaged ZIP header lies about
// the size. Scheduling reads the same bounded manifest as full verification.
fn read_index(zip: &mut ZipArchive<File>) -> io::Result<Index> {
    let file = zip.by_name(INDEX).map_err(zip_err)?;
    let size = file.size();
    if size > MAX_MANIFEST {
        return Err(bad("Backup index too large"));
    }
    let mut bytes = Vec::new();
    file.take(size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size {
        return Err(bad("Backup index has the wrong size"));
    }
    serde_json::from_slice(&bytes).map_err(zip_err)
}

// Use the same bounded streaming check for inspection, backup creation and
// extraction, including sync downloads. Never write more than the verified manifest allows.
pub(crate) fn copy_checked(input: &mut impl Read, output: &mut impl Write, bytes: u64, sha256: &str, message: &str) -> io::Result<()> {
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > bytes {
            return Err(bad(message));
        }
        hash.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    if size != bytes || format!("{:x}", hash.finalize()) != sha256 {
        return Err(bad(message));
    }
    Ok(())
}

fn read_verified(path: &Path, expected: &str) -> io::Result<(Index, ZipArchive<File>)> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(bad("Backup is not a regular file"));
    }
    let mut zip = ZipArchive::new(File::open(path)?).map_err(zip_err)?;
    if zip.len() > MAX_ENTRIES + 1 {
        return Err(bad("Too many backup files"));
    }
    let index = read_index(&mut zip)?;
    if index.version != 1
        || index.id != expected
        || !valid_id(&index.id)
        || index.created.len() != 20
        || nocturne_model::time::long_from_iso_at(&index.created, 0).is_none()
        || index.files.len() + 1 != zip.len()
    {
        return Err(bad("Invalid backup index"));
    }
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut item = zip.by_index(i).map_err(zip_err)?;
        let name = item.name().to_owned();
        if !names.insert(name.to_lowercase()) || !item.is_file() || item.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(bad("Unsafe backup entry"));
        }
        if name == INDEX {
            continue;
        }
        if !safe_rel(&name) || item.enclosed_name().is_none() {
            return Err(bad("Unsafe backup path"));
        }
        let record = index.files.get(&name).ok_or_else(|| bad("Unexpected backup entry"))?;
        total = total.saturating_add(record.size);
        if total > MAX_BYTES || item.size() != record.size {
            return Err(bad("Backup exceeds limits or has wrong size"));
        }
        copy_checked(&mut item, &mut io::sink(), record.size, &record.sha256, "Backup checksum does not match")?;
    }
    if !index.files.contains_key("_node.toml") {
        return Err(bad("Backup lacks notebook metadata"));
    }
    Ok((index, zip))
}
/// List verified snapshots of one notebook, newest first.
pub fn backups(root: &Path) -> io::Result<Vec<Backup>> {
    let dir = backup_dir(root, false)?;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        let Some(id) = name.strip_suffix(".zip").filter(|s| valid_id(s)) else { continue };
        let bytes = fs::symlink_metadata(item.path()).map(|m| m.len()).unwrap_or(0);
        match read_verified(&item.path(), id) {
            Ok((index, _)) => out.push(Backup { id: id.into(), bytes, automatic: index.automatic, created: index.created, problem: None }),
            Err(e) => out.push(Backup { id: id.into(), bytes, automatic: false, created: String::new(), problem: Some(e.to_string()) }),
        }
    }
    out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
    Ok(out)
}
/// Whether this notebook needs an automatic snapshot today (UTC).
/// Only today's candidate archives are fully verified; older archives are not read in full.
pub fn daily_due(root: &Path) -> io::Result<bool> {
    let dir = backup_dir(root, false)?;
    if !dir.exists() {
        return Ok(true);
    }
    let now = iso_now();
    let today = now.get(..10).ok_or_else(|| bad("Invalid clock"))?;
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        let Some(id) = name.strip_suffix(".zip").filter(|s| valid_id(s)) else { continue };
        if !fs::symlink_metadata(item.path())?.file_type().is_file() {
            continue;
        }
        let Ok(file) = File::open(item.path()) else { continue };
        let Ok(mut zip) = ZipArchive::new(file) else { continue };
        if zip.len() > MAX_ENTRIES + 1 {
            continue;
        }
        let comment = std::str::from_utf8(zip.comment()).unwrap_or_default();
        let candidate = if let Some(marker) = comment.strip_prefix("nocturne-backup-v1:") {
            marker.split_once('|').is_some_and(|(date, automatic)| date.get(..10) == Some(today) && automatic == "true")
        } else {
            // Archives without a scheduling marker are checked using their bounded index only.
            read_index(&mut zip).is_ok_and(|index| index.automatic && index.created.get(..10) == Some(today))
        };
        if candidate && read_verified(&item.path(), id).is_ok_and(|(index, _)| index.automatic && index.created.get(..10) == Some(today)) {
            return Ok(false);
        }
    }
    Ok(true)
}
/// Create a verified snapshot; retain the latest seven automatic snapshots.
pub fn create_backup(root: &Path, automatic: bool) -> io::Result<Backup> {
    let dir = backup_dir(root, true)?;
    let files = scan(root)?;
    validate_backup_tree(root)?;
    let id = new_id();
    let created = iso_now();
    let tmp = dir.join(format!(".{id}.tmp"));
    let final_path = archive_path(&dir, &id)?;
    let out = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        let mut zip = ZipWriter::new(out);
        zip.set_comment(format!("nocturne-backup-v1:{created}|{automatic}"));
        for (rel, record) in &files {
            zip.start_file(rel, SimpleFileOptions::default()).map_err(zip_err)?;
            let path = root.join(rel);
            if !fs::symlink_metadata(&path)?.file_type().is_file() {
                return Err(bad("Notebook changed during backup"));
            }
            let mut input = File::open(path)?;
            copy_checked(&mut input, &mut zip, record.size, &record.sha256, "Notebook changed during backup")?;
        }
        let index = Index { version: 1, id: id.clone(), created: created.clone(), automatic, files: files.clone() };
        let data = serde_json::to_vec(&index).map_err(zip_err)?;
        if data.len() as u64 > MAX_MANIFEST {
            return Err(bad("Backup index too large"));
        }
        zip.start_file(INDEX, SimpleFileOptions::default()).map_err(zip_err)?;
        zip.write_all(&data)?;
        zip.finish().map_err(zip_err)?.sync_all()?;
        if scan(root)? != files {
            return Err(bad("Notebook changed during backup; try again"));
        }
        validate_backup_tree(root)?;
        read_verified(&tmp, &id)?;
        publish_file(&tmp, &final_path)?;
        read_verified(&final_path, &id)?;
        fs::remove_file(&tmp)?;
        // Persist the replacement before pruning even one earlier snapshot.
        nocturne_store::page::sync_directory(&dir).map_err(io::Error::other)?;
        let backup = Backup { id: id.clone(), bytes: fs::metadata(&final_path)?.len(), automatic, created: created.clone(), problem: None };
        if automatic {
            let all = backups(root)?;
            // Archive timestamps have one-second resolution and IDs are random.
            // Retain the snapshot just returned even on a tie or after clock rollback.
            for old in all.into_iter().filter(|b| b.automatic && b.problem.is_none() && b.id != id).skip(6) {
                delete_backup(root, &old.id)?;
            }
        }
        Ok(backup)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
/// Delete exactly one snapshot selected by its ID.
pub fn delete_backup(root: &Path, id: &str) -> io::Result<()> {
    let dir = backup_dir(root, false)?;
    let path = archive_path(&dir, id)?;
    if !fs::symlink_metadata(&path)?.file_type().is_file() {
        return Err(bad("Backup is not a regular file"));
    }
    fs::remove_file(path)?;
    nocturne_store::page::sync_directory(&dir).map_err(io::Error::other)
}
/// Export an intact verified archive without overwriting an existing file.
pub fn export_backup(root: &Path, id: &str, destination: &Path) -> io::Result<()> {
    let source = archive_path(&backup_dir(root, false)?, id)?;
    let parent = destination.parent().ok_or_else(|| bad("Invalid export destination"))?;
    let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let parent = fs::canonicalize(parent)?;
    let notebook_path = fs::canonicalize(root)?;
    if parent.starts_with(&notebook_path)
        || parent.components().any(|part| matches!(part, std::path::Component::Normal(name) if name.to_string_lossy().starts_with('.')))
        || destination.file_name().is_none_or(|name| {
            let name = name.to_string_lossy();
            name.starts_with('.') || name.eq_ignore_ascii_case("settings.toml")
        })
    {
        return Err(bad("Choose an export location outside notebooks and hidden settings folders"));
    }
    read_verified(&source, id)?;
    let temporary = parent.join(format!(".nocturne-export-{}.tmp", new_id()));
    let mut out = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    let result = (|| {
        io::copy(&mut File::open(source)?, &mut out)?;
        out.sync_all()?;
        drop(out);
        read_verified(&temporary, id)?;
        publish_file(&temporary, destination)?;
        read_verified(destination, id)?;
        Ok(())
    })();
    let _ = fs::remove_file(temporary);
    result
}

// Follow the same node boundaries as the store, bounding every file before its
// parser reads it. In particular, arbitrary files under assets are not pages.
fn validate_node_tree(dir: &Path, is_root: bool) -> io::Result<()> {
    let mut node_file = None;
    for (name, limit) in [
        ("index.html", nocturne_store::page::MAX_PAGE_BYTES as u64),
        ("index.md", nocturne_store::page::MAX_PAGE_BYTES as u64),
        ("_node.toml", 1024 * 1024),
    ] {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.file_type().is_file() => return Err(bad(format!("Node file is not a regular file: {}", path.display()))),
            Ok(meta) if meta.len() > limit => return Err(bad(format!("Node file is too large to restore: {}", path.display()))),
            Ok(_) => {
                node_file = Some(path);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let Some(file) = node_file else { return Ok(()) };
    let node = tree::read_node(dir).ok_or_else(|| bad("Invalid notebook node"))?;
    if is_root && node.kind != NodeKind::Notebook {
        return Err(bad("Select a notebook folder"));
    }
    if node.id.is_empty() {
        return Err(bad(format!("Node has no ID: {}", dir.display())));
    }
    if file.file_name().is_some_and(|name| name == "_node.toml") {
        let text = fs::read_to_string(&file)?;
        let count = |key: &str| text.lines().filter(|line| line.split_once('=').is_some_and(|(field, _)| field.trim() == key)).count();
        if count("id") != 1 || (is_root && count("title") != 1) {
            return Err(bad(format!("Node metadata cannot be safely restored: {}", file.display())));
        }
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "assets" || name.starts_with('.') {
            continue;
        }
        if entry.file_type()?.is_dir() {
            validate_node_tree(&entry.path(), false)?;
        }
    }
    Ok(())
}
fn validate_backup_tree(root: &Path) -> io::Result<tree::Node> {
    validate_node_tree(root, true)?;
    let tree = tree::load_tree(root).ok_or_else(|| bad("Backup does not contain a notebook"))?;
    if tree.info.kind != NodeKind::Notebook {
        return Err(bad("Backup does not contain a notebook"));
    }
    map_nodes(&tree, &mut BTreeMap::new())?;
    Ok(tree)
}

// A hard link publishes a completed file atomically where supported. On filesystems
// without hard links, exclusively create a copy; never replace an existing file.
fn publish_file(source: &Path, destination: &Path) -> io::Result<()> {
    if fs::hard_link(source, destination).is_ok() {
        return Ok(());
    }
    let mut input = File::open(source)?;
    let mut output = OpenOptions::new().write(true).create_new(true).open(destination)?;
    let result = io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

fn map_nodes(node: &tree::Node, ids: &mut BTreeMap<String, String>) -> io::Result<()> {
    if node.info.id.is_empty() || ids.insert(node.info.id.clone(), new_id()).is_some() {
        return Err(bad("Notebook contains missing or duplicate node IDs"));
    }
    for child in &node.children {
        map_nodes(child, ids)?;
    }
    Ok(())
}
fn remap_links(text: &str, ids: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut remaining = text;
    while let Some(at) = remaining.find("nocturne:/") {
        out.push_str(&remaining[..at]);
        remaining = &remaining[at..];
        let end = remaining.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')')).unwrap_or(remaining.len());
        let url = &remaining[..end];
        let mut replaced = url.to_owned();
        if let Some(q) = url.find('?') {
            let query_end = url.find('#').unwrap_or(url.len());
            if q < query_end {
                let mut offset = q + 1;
                for pair in url[q + 1..query_end].split('&') {
                    let prefix = if pair.starts_with("id=") {
                        Some(3)
                    } else if pair.starts_with("amp;id=") {
                        Some(7)
                    } else {
                        None
                    };
                    if let Some(prefix) = prefix
                        && let Some(new) = ids.get(&pair[prefix..])
                    {
                        let start = offset + prefix;
                        let end = offset + pair.len();
                        replaced = format!("{}{new}{}", &url[..start], &url[end..]);
                        break;
                    }
                    offset += pair.len() + 1;
                }
            }
        }
        out.push_str(&replaced);
        remaining = &remaining[end..];
    }
    out.push_str(remaining);
    out
}
fn write_synced(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

fn rewrite_nodes(node: &tree::Node, ids: &BTreeMap<String, String>, root: bool) -> io::Result<()> {
    let id = ids.get(&node.info.id).ok_or_else(|| bad("Missing node ID"))?;
    if node.info.kind == NodeKind::Page {
        let (format, path) = tree::page_file(&node.path).ok_or_else(|| bad("Missing page"))?;
        if fs::metadata(&path)?.len() > nocturne_store::page::MAX_PAGE_BYTES as u64 {
            return Err(bad("Page too large to restore safely"));
        }
        let text = remap_links(&fs::read_to_string(&path)?, ids);
        let updated = match format {
            PageFormat::Html => html::set_meta(&text, "nocturne:id", id),
            PageFormat::Cmgfm => {
                let (front, body) = frontmatter::split_front(&text);
                format!("{}{body}", frontmatter::set_value(&front, "id", &kv::quote(id)))
            }
        };
        write_synced(&path, &updated)?;
    } else {
        let path = node.path.join("_node.toml");
        if fs::metadata(&path)?.len() > 1024 * 1024 {
            return Err(bad("Node metadata too large"));
        }
        let text = fs::read_to_string(&path)?;
        let mut updated = String::new();
        let mut found_id = false;
        let mut found_title = false;
        for line in text.split_inclusive('\n') {
            let key = line.split_once('=').map(|(key, _)| key.trim());
            if key == Some("id") {
                if found_id {
                    return Err(bad("Duplicate node ID field"));
                }
                found_id = true;
                updated.push_str(&format!("id = {}\n", kv::quote(id)));
            } else if root && key == Some("title") {
                if found_title {
                    return Err(bad("Duplicate notebook title field"));
                }
                found_title = true;
                updated.push_str(&format!("title = {}\n", kv::quote(&format!("{} (Restored)", node.info.title))));
            } else {
                updated.push_str(line);
            }
        }
        if !found_id {
            return Err(bad("Missing node ID field"));
        }
        if root && !found_title {
            return Err(bad("Missing notebook title field"));
        }
        write_synced(&path, &updated)?;
    }
    for child in &node.children {
        rewrite_nodes(child, ids, false)?;
    }
    Ok(())
}
// Publish the root marker last so readers cannot open a partial page or notebook.
fn publish_dir(source: &Path, dest: &Path, marker: Option<&str>) -> io::Result<()> {
    for item in fs::read_dir(source)? {
        let item = item?;
        if marker.is_some_and(|name| item.file_name() == name) {
            continue;
        }
        let ty = item.file_type()?;
        let target = dest.join(item.file_name());
        if ty.is_dir() {
            fs::create_dir(&target)?;
            publish_dir(&item.path(), &target, None)?;
        } else if ty.is_file() {
            publish_file(&item.path(), &target)?;
        } else {
            return Err(bad("Unexpected restored item"));
        }
    }
    nocturne_store::page::sync_directory(dest).map_err(io::Error::other)?;
    if let Some(name) = marker {
        publish_file(&source.join(name), &dest.join(name))?;
        nocturne_store::page::sync_directory(dest).map_err(io::Error::other)?;
        if let Some(parent) = dest.parent() {
            nocturne_store::page::sync_directory(parent).map_err(io::Error::other)?;
        }
    }
    Ok(())
}
// Recheck the selected bytes at the actual write boundary. A change to the
// source after verification cannot sneak into a recovered copy.
fn extract_verified(zip: &mut ZipArchive<File>, rel: &str, record: &Record, dest: &Path) -> io::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut item = zip.by_name(rel).map_err(zip_err)?;
    let mut out = OpenOptions::new().write(true).create_new(true).open(dest)?;
    copy_checked(&mut item, &mut out, record.size, &record.sha256, "Backup changed during restore")?;
    out.sync_all()
}

/// Restore a verified snapshot to a new sibling notebook; existing notebooks are never replaced.
pub fn restore_backup(root: &Path, id: &str) -> io::Result<PathBuf> {
    let source = archive_path(&backup_dir(root, false)?, id)?;
    let (index, mut zip) = read_verified(&source, id)?;
    let parent = root.parent().ok_or_else(|| bad("Notebook has no parent"))?;
    let stage = parent.join(format!(".nocturne-restore-{}", new_id()));
    fs::create_dir(&stage)?;
    let result = (|| {
        for (rel, record) in &index.files {
            extract_verified(&mut zip, rel, record, &stage.join(rel))?;
        }
        let node = validate_backup_tree(&stage)?;
        let base = root.file_name().and_then(|s| s.to_str()).ok_or_else(|| bad("Invalid notebook name"))?;
        let mut ids = BTreeMap::new();
        map_nodes(&node, &mut ids)?;
        rewrite_nodes(&node, &ids, true)?;
        for n in 1..=10_000 {
            let name = if n == 1 { format!("{base}-restored") } else { format!("{base}-restored-{n}") };
            let dest = parent.join(&name);
            let occupied = fs::read_dir(parent)?.filter_map(Result::ok).any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(&name));
            if occupied {
                continue;
            }
            match fs::create_dir(&dest) {
                Ok(()) => {
                    if let Err(error) = publish_dir(&stage, &dest, Some("_node.toml")) {
                        let _ = fs::remove_dir_all(&dest);
                        return Err(error);
                    }
                    return Ok(dest);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(bad("Could not find a free notebook name"))
    })();
    let _ = fs::remove_dir_all(stage);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{Settings, ops, page, testing::TempDir};

    #[test]
    fn a_missing_backup_source_does_not_create_an_empty_export() {
        let temp = TempDir::new("backup-export-missing-source");
        let source = temp.path().join("missing.zip");
        let destination = temp.path().join("export.zip");
        assert_eq!(publish_file(&source, &destination).expect_err("missing source").kind(), io::ErrorKind::NotFound);
        assert!(!destination.exists());
    }

    #[test]
    fn backups_restore_new_ids_and_internal_links_for_both_formats() {
        for format in PageFormat::ALL {
            let t = TempDir::new("backup-restore");
            let settings = Settings::at(t.path().join("settings.toml"));
            let library = t.path().join("library");
            let book = ops::create_notebook(&library, "Book", Some(format), &settings).expect("notebook");
            let section = ops::create_node(&book, "Notes", NodeKind::Section, None, &settings).expect("section");
            let one = ops::create_node(&section, "One", NodeKind::Page, None, &settings).expect("page");
            let two = ops::create_node(&section, "Two", NodeKind::Page, None, &settings).expect("page");
            let original_id = tree::read_node(&two).expect("node").id;
            let target = format!("nocturne:/book/notes/two?id={original_id}");
            let body = if format == PageFormat::Html { format!("<p><a href=\"{target}\">Two</a></p>") } else { format!("[Two]({target})") };
            page::save_body(&one, &body).expect("link");
            fs::create_dir_all(one.join("assets")).expect("assets");
            fs::write(one.join("assets/picture.bin"), b"picture").expect("asset");
            fs::write(book.join(".hidden"), b"private").expect("hidden");
            let snapshot = create_backup(&book, false).expect("backup");
            assert_eq!(backups(&book).expect("list").len(), 1);
            let export = t.path().join("export.zip");
            export_backup(&book, &snapshot.id, &export).expect("export");
            assert!(export_backup(&book, &snapshot.id, &export).is_err());
            page::save_body(&one, "later edit").expect("edit");
            let restored = restore_backup(&book, &snapshot.id).expect("restore");
            let rone = restored.join("notes/one");
            let rtwo = restored.join("notes/two");
            let new_id = tree::read_node(&rtwo).expect("new page").id;
            assert_ne!(original_id, new_id);
            assert_ne!(tree::read_node(&book).expect("original").id, tree::read_node(&restored).expect("restored").id);
            let text = fs::read_to_string(rone.join(format.file_name())).expect("restored page");
            assert!(text.contains(&format!("?id={new_id}")));
            assert!(!text.contains(&format!("?id={original_id}")));
            assert_eq!(
                nocturne_store::links::resolve(&library, &rone, &format!("nocturne:/book/notes/two?id={new_id}")),
                nocturne_store::links::Link::Node(rtwo)
            );
            assert_eq!(fs::read(rone.join("assets/picture.bin")).expect("asset"), b"picture");
            assert!(!restored.join(".hidden").exists());
            assert!(page::load_page(&one).expect("original page").body.contains("later edit"));
            let second = restore_backup(&book, &snapshot.id).expect("second restore");
            assert_ne!(restored, second);
        }
    }
    #[test]
    fn backup_refuses_unfinished_restore_and_invalid_node_ids() {
        let t = TempDir::new("backup-pending-restore");
        let settings = Settings::at(t.path().join("settings.toml"));
        let book = ops::create_notebook(t.path(), "Book", Some(PageFormat::Cmgfm), &settings).expect("notebook");
        let section = ops::create_node(&book, "Notes", NodeKind::Section, None, &settings).expect("section");
        let note = ops::create_node(&section, "Page", NodeKind::Page, None, &settings).expect("page");
        page::save_body(&note, "new words").expect("save");
        let checkpoint = page::versions(&note).expect("history")[0].id.clone();
        let journal = note.join(".nocturne/restore.toml");
        fs::write(&journal, format!("backup = \"{checkpoint}\"\n")).expect("pending journal");
        let error = create_backup(&book, false).expect_err("unfinished restore");
        assert!(error.to_string().contains("Open the page"));
        assert!(backups(&book).expect("no new backup").is_empty());
        page::load_page(&note).expect("finish restore");
        create_backup(&book, false).expect("backup after recovery");
        fs::write(note.join("index.md"), "---\nid: \"\"\n---\nmissing ID\n").expect("invalid id");
        assert!(create_backup(&book, false).is_err());
        assert_eq!(backups(&book).expect("existing backup retained").len(), 1);
    }

    #[test]
    fn validation_bounds_real_page_files_but_not_asset_names() {
        let t = TempDir::new("backup-page-limit");
        let settings = Settings::at(t.path().join("settings.toml"));
        let book = ops::create_notebook(t.path(), "Book", Some(PageFormat::Cmgfm), &settings).expect("notebook");
        let section = ops::create_node(&book, "Notes", NodeKind::Section, None, &settings).expect("section");
        let note = ops::create_node(&section, "Page", NodeKind::Page, None, &settings).expect("page");
        let assets = note.join("assets");
        fs::create_dir_all(&assets).expect("assets");
        File::create(assets.join("index.md")).expect("asset").set_len(nocturne_store::page::MAX_PAGE_BYTES as u64 + 1).expect("large asset");
        validate_backup_tree(&book).expect("asset is not a page");
        File::create(note.join("index.md")).expect("page").set_len(nocturne_store::page::MAX_PAGE_BYTES as u64 + 1).expect("large page");
        assert!(validate_backup_tree(&book).is_err());
    }

    #[test]
    fn remaps_only_the_internal_id_query_parameter() {
        let ids = BTreeMap::from([("old".to_string(), "new".to_string())]);
        let text = "nocturne:/book/page?otherid=old&amp;id=old#part nocturne:/book/page";
        assert_eq!(remap_links(text, &ids), "nocturne:/book/page?otherid=old&amp;id=new#part nocturne:/book/page");
    }

    #[cfg(unix)]
    #[test]
    fn local_symlinks_are_excluded() {
        let t = TempDir::new("backup-symlink");
        let settings = Settings::at(t.path().join("settings.toml"));
        let book = ops::create_notebook(t.path(), "Book", None, &settings).expect("notebook");
        let outside = t.path().join("private");
        fs::write(&outside, b"private contents").expect("private data");
        std::os::unix::fs::symlink(&outside, book.join("linked.txt")).expect("link");
        let backup = create_backup(&book, false).expect("backup");
        let restored = restore_backup(&book, &backup.id).expect("restore");
        assert!(!restored.join("linked.txt").exists());
        assert_eq!(fs::read(outside).expect("private"), b"private contents");
    }

    #[test]
    fn traversal_archives_and_exports_into_notebooks_are_refused() {
        let t = TempDir::new("backup-untrusted");
        let settings = Settings::at(t.path().join("settings.toml"));
        let book = ops::create_notebook(t.path(), "Book", None, &settings).expect("notebook");
        let snapshot = create_backup(&book, false).expect("backup");
        assert!(export_backup(&book, &snapshot.id, &book.join("export.zip")).is_err());
        let archive = archive_path(&backup_dir(&book, false).expect("folder"), &snapshot.id).expect("path");
        let mut zip = ZipWriter::new(File::create(&archive).expect("replace with invalid archive"));
        let payload = b"outside";
        let mut files = BTreeMap::new();
        files.insert("../outside".to_string(), Record { size: payload.len() as u64, sha256: format!("{:x}", Sha256::digest(payload)) });
        zip.start_file("../outside", SimpleFileOptions::default()).expect("entry");
        zip.write_all(payload).expect("payload");
        zip.start_file(INDEX, SimpleFileOptions::default()).expect("index");
        let index = Index { version: 1, id: snapshot.id.clone(), created: iso_now(), automatic: false, files };
        serde_json::to_writer(&mut zip, &index).expect("index data");
        zip.finish().expect("finish");
        assert!(restore_backup(&book, &snapshot.id).is_err());
        assert!(!t.path().join("outside").exists());
        assert!(backups(&book).expect("list")[0].problem.is_some());
    }

    #[test]
    fn retention_and_damaged_archives_are_safe() {
        let t = TempDir::new("backup-retention");
        let settings = Settings::at(t.path().join("settings.toml"));
        let book = ops::create_notebook(t.path(), "Book", None, &settings).expect("notebook");
        assert!(daily_due(&book).expect("due initially"));
        let manual = create_backup(&book, false).expect("manual");
        assert!(daily_due(&book).expect("manual does not satisfy daily backup"));
        for _ in 0..8 {
            let recent = create_backup(&book, true).expect("automatic");
            let path = archive_path(&backup_dir(&book, false).expect("folder"), &recent.id).expect("path");
            assert!(path.exists(), "retention must not remove the just-created snapshot on a timestamp tie");
        }
        assert!(!daily_due(&book).expect("automatic backup today"));
        let list = backups(&book).expect("list");
        assert_eq!(list.len(), 8);
        assert_eq!(list.iter().filter(|b| b.automatic).count(), 7);
        assert!(list.iter().any(|b| b.id == manual.id));
        assert!(delete_backup(&book, "../other").is_err());
        let archive = archive_path(&backup_dir(&book, false).expect("folder"), &manual.id).expect("path");
        fs::write(&archive, b"damaged").expect("damage");
        assert!(restore_backup(&book, &manual.id).is_err());
        let listed = backups(&book).expect("list damaged backup");
        assert!(listed.iter().any(|entry| entry.id == manual.id && entry.problem.is_some()));
        create_backup(&book, true).expect("create with damaged backup");
        assert!(backups(&book).expect("list").iter().any(|entry| entry.id == manual.id && entry.problem.is_some()));
        assert!(tree::read_node(&book).is_some());
        delete_backup(&book, &manual.id).expect("delete damaged snapshot");
        assert_eq!(backups(&book).expect("list").len(), 7);
    }
}
