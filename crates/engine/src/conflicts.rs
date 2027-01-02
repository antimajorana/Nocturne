//! Read-only sync-conflict review and recovery into a separately identified page.
//!
//! Neither review nor recovery changes the original page or its conflict copy.
//! Recovery copies the page's files and assets, excluding child pages, hidden
//! state and every conflict copy. The incoming file replaces only its counterpart
//! in that private copy, which is published with a fresh identity and folder.

use nocturne_formats::{frontmatter, html};
use nocturne_model::{NodeKind, PageFormat, id::new_id, kv, names, time::iso_now};
use nocturne_store::{page::MAX_PAGE_BYTES, tree};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_COPY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_REVIEW_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_COPY_ENTRIES: usize = 10_000;
const MAX_CONFLICTS: usize = 512;
const MAX_DEPTH: usize = 64;
const PREVIEW_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub path: PathBuf,
    pub original: PathBuf,
    pub bytes: u64,
    /// SHA-256 of the notebook-relative conflict path, a NUL separator, and bytes.
    pub digest: String,
    pub can_recover: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Fingerprint {
    bytes: u64,
    digest: String,
}

#[derive(Clone)]
struct Recovery {
    page: PathBuf,
    format: PageFormat,
    incoming: PathBuf,
}

fn bad(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Finds conflict filenames emitted by sync, without following symbolic links.
/// The digest is stable across reviews and changes when the incoming bytes change.
pub fn list(root: &Path) -> io::Result<Vec<Conflict>> {
    let root = notebook_root(root)?;
    let mut pending = vec![(root.clone(), 0usize)];
    let mut found = Vec::new();
    let mut entries = 0usize;
    let mut bytes = 0u64;
    while let Some((dir, depth)) = pending.pop() {
        if depth > MAX_DEPTH {
            return Err(bad("The notebook is too deeply nested to review conflicts"));
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            entries += 1;
            if entries > MAX_ENTRIES {
                return Err(bad("The notebook has too many files to review conflicts"));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if excluded(&name) {
                continue;
            }
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.is_dir() {
                pending.push((entry.path(), depth + 1));
            } else if meta.is_file() && original_name(&name).is_some() {
                bytes = bytes.saturating_add(meta.len());
                if bytes > MAX_REVIEW_BYTES || found.len() >= MAX_CONFLICTS {
                    return Err(bad("The conflict review exceeds its size limit"));
                }
                found.push(describe(&root, &entry.path())?);
            }
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

/// Bounded plain text, or drawing statistics, for current and incoming files.
/// No rendering or external content is executed. A changed conflict must be listed again.
pub fn preview(root: &Path, conflict: &Conflict) -> io::Result<(String, String)> {
    let root = notebook_root(root)?;
    let current = validate(&root, conflict)?;
    let incoming = read_bytes(&current.path, MAX_FILE_BYTES)?;
    verify_incoming(&root, &current, &incoming)?;
    let before = match checked_file(&root, &current.original) {
        Ok(()) => describe_preview(&current.original, &read_bytes(&current.original, MAX_FILE_BYTES)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => "The current file is missing.".to_string(),
        Err(error) => return Err(error),
    };
    let after = describe_preview(&current.original, &incoming);
    // Revalidate after reading both sides, so the review is never silently bound
    // to an incoming revision other than the one the caller selected.
    validate(&root, conflict)?;
    Ok((before, after))
}

/// Creates a new sibling page. The source page, incoming copy, child pages and
/// all hidden history remain untouched. Every action validates the supplied
/// paths and digest itself; a caller cannot grant access by forging a Conflict.
pub fn recover(root: &Path, conflict: &Conflict, title: &str) -> io::Result<PathBuf> {
    let root = notebook_root(root)?;
    let selected = validate(&root, conflict)?;
    if !selected.can_recover {
        return Err(bad("This conflict cannot be recovered as a page"));
    }
    let recovery = recovery_plan(&root, &selected)?.ok_or_else(|| bad("This conflict cannot be recovered as a page"))?;
    crate::recovery::guard_page_restore(&recovery.page)?;
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 200 || title.chars().any(char::is_control) {
        return Err(bad("A recovered page needs a title of 1 to 200 characters"));
    }
    let parent = recovery.page.parent().ok_or_else(|| bad("The original page has no parent"))?;
    checked_directory(&root, parent)?;
    let id = new_id();
    let stage = parent.join(format!(".nocturne-conflict-{id}"));
    fs::create_dir(&stage)?;
    let result = (|| -> io::Result<PathBuf> {
        let source = source_files(&root, &recovery.page, recovery.format)?;
        let mut copied = BTreeMap::new();
        let mut total = 0u64;
        for rel in source {
            let from = recovery.page.join(&rel);
            checked_file(&root, &from)?;
            let destination = stage.join(&rel);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let fingerprint = copy_file(&from, &destination)?;
            total = total.saturating_add(fingerprint.bytes);
            if total > MAX_COPY_BYTES {
                return Err(bad("The recovered page would exceed 256 MiB"));
            }
            copied.insert(rel, fingerprint);
        }
        // Read the incoming revision once more at the actual write boundary.
        validate(&root, conflict)?;
        let incoming = read_bytes(&selected.path, MAX_FILE_BYTES)?;
        verify_incoming(&root, &selected, &incoming)?;
        let incoming_target = stage.join(&recovery.incoming);
        if let Some(parent) = incoming_target.parent() {
            fs::create_dir_all(parent)?;
        }
        let previous = copied.get(&recovery.incoming).map_or(0, |file| file.bytes);
        if total.saturating_sub(previous).saturating_add(incoming.len() as u64) > MAX_COPY_BYTES {
            return Err(bad("The recovered page would exceed 256 MiB"));
        }
        replace_staged(&incoming_target, &incoming)?;
        let page_path = stage.join(recovery.format.file_name());
        let text = String::from_utf8(read_bytes(&page_path, MAX_PAGE_BYTES as u64)?).map_err(|_| bad("The page is not UTF-8 text"))?;
        validate_page(recovery.format, &text)?;
        let text = identity(recovery.format, &text, &id, title);
        if text.len() > MAX_PAGE_BYTES {
            return Err(bad("The recovered page is too large"));
        }
        replace_staged(&page_path, text.as_bytes())?;
        // Keep legacy per-page node metadata consistent, without carrying its ID.
        let node = stage.join("_node.toml");
        if node.is_file() {
            let mut values = kv::parse(&String::from_utf8(read_bytes(&node, 1024 * 1024)?).map_err(|_| bad("Page metadata is not UTF-8 text"))?);
            values.insert("id".into(), id.clone());
            values.insert("title".into(), title.to_string());
            values.insert("kind".into(), "page".into());
            replace_staged(&node, kv::render(&values).as_bytes())?;
        }
        // Detect concurrent source edits, removals and additions. A mixed revision
        // is discarded privately rather than published as a recovered page.
        let after = source_files(&root, &recovery.page, recovery.format)?;
        if after != copied.keys().cloned().collect::<Vec<_>>() {
            return Err(bad("The original page changed during recovery; review it again"));
        }
        for (rel, fingerprint) in copied {
            let path = recovery.page.join(rel);
            checked_file(&root, &path)?;
            if file_fingerprint(&path, &[])? != fingerprint {
                return Err(bad("The original page changed during recovery; review it again"));
            }
        }
        validate(&root, conflict)?;
        crate::recovery::guard_page_restore(&recovery.page)?;
        // Reserve a new folder exclusively. Move the complete index file last:
        // tree readers see a page only once all its other files are in place.
        // This avoids rename-over-existing semantics on both POSIX and Windows.
        let target = parent.join(format!("{}-{}", names::slug(title), new_id()));
        fs::create_dir(&target)?;
        let published = publish(&stage, &target, recovery.format);
        if let Err(error) = published {
            let _ = fs::remove_dir_all(&target);
            return Err(error);
        }
        Ok(target)
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

fn notebook_root(root: &Path) -> io::Result<PathBuf> {
    let absolute = if root.is_absolute() { root.to_path_buf() } else { std::env::current_dir()?.join(root) };
    if !absolute.is_absolute() {
        return Err(bad("The notebook path has no filesystem root"));
    }
    let mut checked = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => continue,
            Component::ParentDir => return Err(bad("Notebook paths cannot contain parent traversal")),
            // Windows canonical paths start with a verbatim drive or UNC
            // prefix. It only names a directory once RootDir is appended.
            Component::Prefix(_) => {
                checked.push(component.as_os_str());
                continue;
            }
            _ => checked.push(component.as_os_str()),
        }
        if !fs::symlink_metadata(&checked)?.is_dir() {
            return Err(bad("Notebook paths must use real folders, without symbolic links"));
        }
    }
    let node = checked.join("_node.toml");
    let metadata = String::from_utf8(read_bytes(&node, 1024 * 1024)?).map_err(|_| bad("The notebook metadata is not UTF-8 text"))?;
    if kv::parse(&metadata).get("kind").map(String::as_str) != Some("notebook") {
        return Err(bad("Select one notebook folder to review its conflicts"));
    }
    Ok(checked)
}

fn excluded(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.') || lower.ends_with(".tmp") || lower.ends_with(".tmp-write") || lower == "thumbs.db" || lower == "desktop.ini"
}

pub(crate) fn original_name(name: &str) -> Option<String> {
    let (stem, tag) = name.rsplit_once(".conflict-")?;
    if stem.is_empty() {
        return None;
    }
    let (tag, extension) = match tag.split_once('.') {
        Some((tag, extension)) if !extension.is_empty() && !extension.contains('.') => (tag, format!(".{extension}")),
        None => (tag, String::new()),
        _ => return None,
    };
    let mut numbers = tag.split('-');
    let timestamp = numbers.next()?;
    if timestamp.is_empty() || !timestamp.bytes().all(|b| b.is_ascii_digit()) || timestamp.parse::<u64>().is_err() {
        return None;
    }
    if let Some(suffix) = numbers.next()
        && (suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) || suffix.parse::<usize>().is_err())
    {
        return None;
    }
    if numbers.next().is_some() {
        return None;
    }
    let original = format!("{stem}{extension}");
    names::validate_component(&original).ok()?;
    Some(original)
}

fn checked_path(root: &Path, path: &Path, file: bool) -> io::Result<()> {
    let relative = path.strip_prefix(root).map_err(|_| bad("The conflict is outside the selected notebook"))?;
    if relative.as_os_str().is_empty() && !file {
        return Ok(());
    }
    let mut current = root.to_path_buf();
    let components = relative.components().collect::<Vec<_>>();
    if components.len() > MAX_DEPTH {
        return Err(bad("The conflict path is too deeply nested"));
    }
    for (index, component) in components.iter().enumerate() {
        let Component::Normal(name) = component else { return Err(bad("The conflict path is not a plain relative path")) };
        let name_text = name.to_str().ok_or_else(|| bad("The conflict path is not Unicode"))?;
        if excluded(name_text) {
            return Err(bad("Hidden files are outside conflict review"));
        }
        names::validate_component(name_text).map_err(bad)?;
        current.push(name);
        let meta = fs::symlink_metadata(&current)?;
        let last_file = file && index + 1 == components.len();
        if (last_file && !meta.is_file()) || (!last_file && !meta.is_dir()) {
            return Err(bad("Conflict paths cannot contain symbolic links or special files"));
        }
    }
    Ok(())
}

fn checked_file(root: &Path, path: &Path) -> io::Result<()> {
    checked_path(root, path, true)
}

fn checked_directory(root: &Path, path: &Path) -> io::Result<()> {
    checked_path(root, path, false)
}

fn describe(root: &Path, path: &Path) -> io::Result<Conflict> {
    checked_file(root, path)?;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| bad("The conflict name is not Unicode"))?;
    let original = path.with_file_name(original_name(name).ok_or_else(|| bad("This is not a sync conflict filename"))?);
    let relative = path.strip_prefix(root).map_err(|_| bad("The conflict is outside the notebook"))?;
    let key =
        relative.iter().map(|part| part.to_str().ok_or_else(|| bad("The conflict path is not Unicode"))).collect::<io::Result<Vec<_>>>()?.join("/");
    let fingerprint = file_fingerprint(path, key.as_bytes())?;
    let mut conflict = Conflict { path: path.to_path_buf(), original, bytes: fingerprint.bytes, digest: fingerprint.digest, can_recover: false };
    conflict.can_recover = recovery_plan(root, &conflict)?.is_some();
    Ok(conflict)
}

fn verify_incoming(root: &Path, selected: &Conflict, bytes: &[u8]) -> io::Result<()> {
    let relative = selected.path.strip_prefix(root).map_err(|_| bad("The conflict is outside the notebook"))?;
    let key =
        relative.iter().map(|part| part.to_str().ok_or_else(|| bad("The conflict path is not Unicode"))).collect::<io::Result<Vec<_>>>()?.join("/");
    let mut hash = Sha256::new();
    hash.update(key.as_bytes());
    hash.update([0]);
    hash.update(bytes);
    if bytes.len() as u64 != selected.bytes || format!("{:x}", hash.finalize()) != selected.digest {
        return Err(bad("The incoming conflict changed while it was read; review it again"));
    }
    Ok(())
}

fn validate(root: &Path, selected: &Conflict) -> io::Result<Conflict> {
    let current = describe(root, &selected.path)?;
    if current.original != selected.original
        || current.bytes != selected.bytes
        || current.digest != selected.digest
        || current.can_recover != selected.can_recover
    {
        return Err(bad("This conflict changed; list and review it again"));
    }
    Ok(current)
}

fn safe_page_file(root: &Path, page: &Path) -> io::Result<Option<(PageFormat, PathBuf)>> {
    for format in PageFormat::ALL {
        let path = page.join(format.file_name());
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                checked_file(root, &path)?;
                return Ok(Some((format, path)));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

fn recovery_plan(root: &Path, conflict: &Conflict) -> io::Result<Option<Recovery>> {
    let name = conflict.original.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let parent = conflict.original.parent().ok_or_else(|| bad("The conflict has no folder"))?;
    let mut candidate = Some(parent);
    while let Some(dir) = candidate.filter(|dir| dir.starts_with(root) && *dir != root) {
        if dir.file_name().and_then(|n| n.to_str()) == Some("assets") {
            let page = dir.parent().ok_or_else(|| bad("The assets folder has no page"))?;
            if let Some((format, _)) = safe_page_file(root, page)? {
                let incoming = conflict.original.strip_prefix(page).map_err(|_| bad("The attachment is outside its page"))?.to_path_buf();
                return Ok(Some(Recovery { page: page.to_path_buf(), format, incoming }));
            }
            return Ok(None);
        }
        candidate = dir.parent();
    }
    if let Some(format) = PageFormat::ALL.into_iter().find(|f| f.file_name() == name) {
        if parent == root {
            return Ok(None);
        }
        let container = parent.parent().ok_or_else(|| bad("The page has no container"))?;
        let node_file = container.join("_node.toml");
        let has_container = if let Some((_, path)) = safe_page_file(root, container)? {
            checked_file(root, &path)?;
            true
        } else {
            checked_file(root, &node_file).is_ok() && tree::read_node(container).is_some_and(|node| node.kind.may_contain().contains(&NodeKind::Page))
        };
        if !has_container {
            return Ok(None);
        }
        let text = read_bytes(&conflict.path, MAX_PAGE_BYTES as u64).ok().and_then(|bytes| String::from_utf8(bytes).ok());
        if !text.as_deref().is_some_and(|text| validate_page(format, text).is_ok()) {
            return Ok(None);
        }
        return Ok(Some(Recovery { page: parent.to_path_buf(), format, incoming: PathBuf::from(format.file_name()) }));
    }
    if name.starts_with("ink") && name.ends_with(".svg") {
        let Ok(bytes) = read_bytes(&conflict.path, MAX_PAGE_BYTES as u64) else { return Ok(None) };
        let valid = std::str::from_utf8(&bytes)
            .ok()
            .is_some_and(|text| nocturne_ink::svg::is_ink(text) && text.contains("</svg>") && nocturne_ink::svg::read(text).is_ok());
        if !valid {
            return Ok(None);
        }
        if let Some((format, _)) = safe_page_file(root, parent)? {
            return Ok(Some(Recovery { page: parent.to_path_buf(), format, incoming: PathBuf::from(name) }));
        }
    }
    Ok(None)
}

pub(crate) fn validate_page(format: PageFormat, text: &str) -> io::Result<()> {
    if text.len() > MAX_PAGE_BYTES || text.contains('\0') {
        return Err(bad("This is not a valid bounded text page"));
    }
    if format == PageFormat::Html && (!text.contains("<head") || !text.contains("</head>") || !text.contains("<body") || !text.contains("</body>")) {
        return Err(bad("The HTML page is missing its head or body"));
    }
    Ok(())
}

fn read_bytes(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(bad("The conflict file is not a regular file or is too large"));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(bad("The conflict file exceeds its size limit"));
    }
    Ok(bytes)
}

fn file_fingerprint(path: &Path, key: &[u8]) -> io::Result<Fingerprint> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(bad("The conflict file is not a regular file or exceeds 128 MiB"));
    }
    let mut hash = Sha256::new();
    if !key.is_empty() {
        hash.update(key);
        hash.update([0]);
    }
    let mut bytes = 0u64;
    let mut buffer = [0; 65536];
    let mut file = File::open(path)?;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > MAX_FILE_BYTES {
            return Err(bad("The conflict file grew beyond 128 MiB"));
        }
        hash.update(&buffer[..n]);
    }
    if !fs::symlink_metadata(path)?.is_file() || bytes != metadata.len() {
        return Err(bad("The conflict file changed while it was read"));
    }
    Ok(Fingerprint { bytes, digest: format!("{:x}", hash.finalize()) })
}

fn describe_preview(path: &Path, bytes: &[u8]) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if name.starts_with("ink")
        && name.ends_with(".svg")
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return match nocturne_ink::svg::read(text) {
            Ok((drawing, skipped)) => {
                let samples: usize = drawing.strokes.iter().map(|stroke| stroke.dabs.len()).sum();
                format!(
                    "Handwriting: {} editable strokes, {samples} pen samples, {skipped} uneditable paths.\n{} bytes.",
                    drawing.strokes.len(),
                    bytes.len()
                )
            }
            Err(error) => format!("Unreadable handwriting: {error}.\n{} bytes.", bytes.len()),
        };
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let text = &text[..text.floor_char_boundary(PREVIEW_BYTES)];
        let text = if name.ends_with(".html") { html::strip_tags(&html::inner(text)) } else { text.to_string() };
        let clean: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t')).collect();
        if bytes.len() > PREVIEW_BYTES { format!("{clean}\n[Preview truncated]") } else { clean }
    } else {
        format!("Binary attachment, {} bytes.", bytes.len())
    }
}

fn source_files(root: &Path, page: &Path, format: PageFormat) -> io::Result<Vec<PathBuf>> {
    checked_directory(root, page)?;
    let mut files = Vec::new();
    let mut pending = vec![(PathBuf::new(), 0usize)];
    let mut entries = 0usize;
    while let Some((relative, depth)) = pending.pop() {
        if depth > MAX_DEPTH {
            return Err(bad("The page's assets are too deeply nested"));
        }
        for entry in fs::read_dir(page.join(&relative))? {
            let entry = entry?;
            entries += 1;
            if entries > MAX_ENTRIES {
                return Err(bad("The page has too many asset folders to recover safely"));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if excluded(&name) || original_name(&name).is_some() {
                continue;
            }
            // A recovery page has one selected format, even if the source folder
            // also contains an alternate index that notebook checks would flag.
            if relative.as_os_str().is_empty() && PageFormat::ALL.iter().any(|other| other.file_name() == name && *other != format) {
                continue;
            }
            let rel = relative.join(&name);
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.is_dir() {
                if !relative.as_os_str().is_empty() || name == "assets" {
                    pending.push((rel, depth + 1));
                }
            } else if meta.is_file() {
                checked_file(root, &entry.path())?;
                files.push(rel);
                if files.len() > MAX_COPY_ENTRIES {
                    return Err(bad("The page has too many files to recover safely"));
                }
            } else {
                return Err(bad("The page contains a symbolic link or special file"));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn copy_file(source: &Path, target: &Path) -> io::Result<Fingerprint> {
    let bytes = read_bytes(source, MAX_FILE_BYTES)?;
    let fingerprint = Fingerprint { bytes: bytes.len() as u64, digest: format!("{:x}", Sha256::digest(&bytes)) };
    let mut output = OpenOptions::new().create_new(true).write(true).open(target)?;
    output.write_all(&bytes)?;
    #[cfg(not(target_arch = "wasm32"))]
    output.sync_all()?;
    Ok(fingerprint)
}

fn replace_staged(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // This directory belongs exclusively to this recovery operation. No source
    // path is accepted here and no conflict copy is ever replaced.
    let mut output = OpenOptions::new().create(true).truncate(true).write(true).open(path)?;
    output.write_all(bytes)?;
    #[cfg(not(target_arch = "wasm32"))]
    output.sync_all()?;
    Ok(())
}

pub(crate) fn identity(format: PageFormat, text: &str, id: &str, title: &str) -> String {
    match format {
        PageFormat::Html => {
            let text = html::set_meta(text, "nocturne:id", &html::escape(id));
            let text = html::set_meta(&text, "nocturne:updated", &iso_now());
            if html::title(&text).is_some() {
                html::replace_between(&text, "<title>", "</title>", &html::escape(title))
            } else {
                text.replacen("</head>", &format!("<title>{}</title></head>", html::escape(title)), 1)
            }
        }
        PageFormat::Cmgfm => {
            let (front, body) = frontmatter::split_front(text);
            let front = if front.is_empty() { "---\n---\n".to_string() } else { front };
            let front = frontmatter::set_value(&front, "id", &kv::quote(id));
            let front = frontmatter::set_value(&front, "title", &kv::quote(title));
            let front = frontmatter::set_value(&front, "updated", &iso_now());
            format!("{front}{body}")
        }
    }
}

fn publish(stage: &Path, target: &Path, format: PageFormat) -> io::Result<()> {
    for entry in fs::read_dir(stage)? {
        let entry = entry?;
        if entry.file_name() != format.file_name() {
            publish_entry(&entry.path(), &target.join(entry.file_name()))?;
        }
    }
    fs::rename(stage.join(format.file_name()), target.join(format.file_name()))
}

/// Move individual files so the browser's virtual filesystem can publish assets
/// too; directory renames are not supported by every notebook host.
fn publish_entry(source: &Path, target: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if metadata.is_dir() {
        fs::create_dir(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            publish_entry(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else if metadata.is_file() {
        fs::rename(source, target)
    } else {
        Err(bad("The staged recovery contains a symbolic link or special file"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{ops, page, settings::Settings, testing::TempDir};

    fn setup(label: &str, format: PageFormat) -> (TempDir, PathBuf, PathBuf) {
        let temp = TempDir::new(label);
        let settings = Settings::at(temp.path().join("settings.toml"));
        // Match Session::new: macOS temporary paths can begin at the /var
        // symlink, and Windows sessions use a verbatim drive path.
        let root = fs::canonicalize(temp.path()).expect("resolve the test workspace");
        let notebook = ops::create_notebook(&root, "Notebook", Some(format), &settings).expect("notebook");
        let section = ops::create_node(&notebook, "Section", NodeKind::Section, None, &settings).expect("section");
        let page = ops::create_node(&section, "Page", NodeKind::Page, Some(format), &settings).expect("page");
        (temp, notebook, page)
    }

    fn incoming_page(page: &Path, format: PageFormat, body: &str) -> PathBuf {
        let path = page.join(format!("index.conflict-1734567890-1.{}", if format == PageFormat::Html { "html" } else { "md" }));
        let text = fs::read_to_string(page.join(format.file_name())).expect("current page");
        let text = match format {
            PageFormat::Html => html::replace_inner(&text, body),
            PageFormat::Cmgfm => format!("{}\n{body}", frontmatter::split_front(&text).0),
        };
        fs::write(&path, text).expect("incoming page");
        path
    }

    fn ink(label: &str) -> String {
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"https://nocturne.org/ns/ink\"><title>{label}</title></svg>")
    }

    fn file_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).expect("read tree") {
                let entry = entry.expect("entry");
                let meta = fs::symlink_metadata(entry.path()).expect("metadata");
                if meta.is_dir() {
                    pending.push(entry.path());
                } else if meta.is_file() {
                    files.insert(entry.path().strip_prefix(root).expect("relative").to_path_buf(), fs::read(entry.path()).expect("contents"));
                }
            }
        }
        files
    }

    #[test]
    fn conflict_review_accepts_the_canonical_notebook_path_used_by_sessions() {
        let (_temp, notebook, page) = setup("canonical-conflict", PageFormat::Cmgfm);
        let incoming = incoming_page(&page, PageFormat::Cmgfm, "incoming words");
        let canonical = fs::canonicalize(&notebook).expect("canonical notebook");
        let rows = list(&canonical).expect("list via canonical path");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, fs::canonicalize(&incoming).expect("canonical file"));
        assert!(preview(&canonical, &rows[0]).expect("preview").1.contains("incoming words"));
        let recovered = recover(&canonical, &rows[0], "Recovered").expect("recover on the canonical volume");
        assert_eq!(page::load_page(&recovered).expect("reopen").body.trim(), "incoming words");
    }

    #[test]
    fn actual_sync_conflict_names_are_recognized_without_false_prefix_matches() {
        assert_eq!(original_name("index.conflict-123.md").as_deref(), Some("index.md"));
        assert_eq!(original_name("ink-2.conflict-123-4.svg").as_deref(), Some("ink-2.svg"));
        assert_eq!(original_name("archive.tar.conflict-0.gz").as_deref(), Some("archive.tar.gz"));
        assert_eq!(original_name("notes.conflict-123").as_deref(), Some("notes"));
        for name in ["index.conflict-yesterday.md", "index.conflict-1-2-3.md", "index.conflict-.md", "index.conflict-1.foo.md", "conflict-123.md"] {
            assert!(original_name(name).is_none(), "{name}");
        }
    }

    #[test]
    fn list_and_preview_are_read_only_and_digest_tracks_path_and_content() {
        for format in PageFormat::ALL {
            let (_temp, notebook, page) = setup("conflict-preview", format);
            page::save_body(&page, "current words").expect("current");
            let incoming = incoming_page(&page, format, "incoming words");
            fs::create_dir_all(page.join(".hidden")).expect("hidden");
            fs::write(page.join(".hidden/index.conflict-123.md"), "not listed").expect("hidden conflict");
            let before = file_tree(&notebook);
            let conflicts = list(&notebook).expect("list");
            assert_eq!(conflicts.len(), 1);
            let conflict = &conflicts[0];
            assert!(conflict.path.is_absolute());
            assert_eq!(conflict.path, incoming);
            assert_eq!(conflict.original, page.join(format.file_name()));
            assert!(conflict.can_recover);
            assert_eq!(conflict.digest.len(), 64);
            let (current, incoming) = preview(&notebook, conflict).expect("preview");
            assert!(current.contains("current words"));
            assert!(incoming.contains("incoming words"));
            assert_eq!(file_tree(&notebook), before);
            let other = page.join(format!("index.conflict-1734567891.{}", if format == PageFormat::Html { "html" } else { "md" }));
            fs::copy(&conflict.path, &other).expect("same content new path");
            let changed = list(&notebook).expect("new listing");
            assert_ne!(changed[0].digest, changed[1].digest);
            fs::write(&conflict.path, b"changed incoming content").expect("change incoming");
            assert!(preview(&notebook, conflict).is_err());
            assert!(recover(&notebook, conflict, "Recovered").is_err());
        }
    }

    #[test]
    fn recovered_pages_have_new_identity_and_preserve_sources_assets_and_layers() {
        for format in PageFormat::ALL {
            let (_temp, notebook, page) = setup("conflict-page-recovery", format);
            let original_id = tree::read_node(&page).expect("original node").id;
            page::save_body(&page, "current local words").expect("current page");
            let incoming = incoming_page(&page, format, "incoming remote words");
            fs::write(page.join("ink.svg"), ink("first layer")).expect("ink");
            fs::write(page.join("ink-2.svg"), ink("second layer")).expect("ink");
            fs::create_dir_all(page.join("assets/nested")).expect("assets");
            fs::write(page.join("assets/nested/file.bin"), [0, 1, 2, 255]).expect("attachment");
            fs::write(page.join("assets/nested/file.conflict-123.bin"), b"another conflict").expect("other conflict");
            fs::create_dir_all(page.join("child")).expect("child folder");
            fs::write(page.join("child/index.md"), "child page must stay behind").expect("child page");
            let before = file_tree(&page);
            let conflict = list(&notebook).expect("conflicts").into_iter().find(|c| c.path == incoming).expect("page conflict");
            let recovered = recover(&notebook, &conflict, "Recovered page").expect("recover");
            assert_eq!(recovered.parent(), page.parent());
            assert_ne!(recovered, page);
            let node = tree::read_node(&recovered).expect("recovered node");
            assert_eq!(node.title, "Recovered page");
            assert!(!node.id.is_empty());
            assert_ne!(node.id, original_id);
            assert_eq!(page::load_page(&recovered).expect("recovered body").body, "incoming remote words");
            assert_eq!(fs::read(recovered.join("assets/nested/file.bin")).expect("asset"), [0, 1, 2, 255]);
            assert_eq!(fs::read(recovered.join("ink.svg")).expect("ink"), fs::read(page.join("ink.svg")).expect("original ink"));
            assert!(recovered.join("ink-2.svg").exists());
            assert!(!recovered.join("child").exists());
            assert!(!recovered.join(".nocturne").exists());
            assert!(!recovered.join(incoming.file_name().expect("name")).exists());
            assert!(!recovered.join("assets/nested/file.conflict-123.bin").exists());
            assert_eq!(file_tree(&page), before, "original files and every conflict are untouched");
            let again = recover(&notebook, &conflict, "Recovered page").expect("recover again");
            assert_ne!(again, recovered);
            assert_ne!(tree::read_node(&again).expect("again").id, node.id);
            assert!(
                fs::read_dir(page.parent().expect("parent")).expect("siblings").all(|entry| !entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".nocturne-conflict-"))
            );
        }
    }

    #[test]
    fn ink_and_nested_attachment_conflicts_recover_into_independent_pages() {
        for format in PageFormat::ALL {
            let (_temp, notebook, page) = setup("conflict-ink-and-asset", format);
            page::save_body(&page, "current words with assets").expect("words");
            fs::write(page.join("ink.svg"), ink("current")).expect("current ink");
            let remote = ink("incoming");
            fs::write(page.join("ink.conflict-123.svg"), &remote).expect("incoming ink");
            fs::create_dir_all(page.join("assets/nested")).expect("assets");
            fs::write(page.join("assets/nested/report.bin"), b"local attachment").expect("original attachment");
            fs::write(page.join("assets/nested/report.conflict-123.bin"), b"remote attachment").expect("incoming attachment");
            let conflicts = list(&notebook).expect("list");
            assert_eq!(conflicts.len(), 2);
            let ink_conflict = conflicts.iter().find(|c| c.original.file_name().is_some_and(|n| n == "ink.svg")).expect("ink conflict");
            let (current, incoming) = preview(&notebook, ink_conflict).expect("ink preview");
            assert!(current.contains("editable strokes"));
            assert!(incoming.contains("editable strokes"));
            let recovered = recover(&notebook, ink_conflict, "Recovered ink").expect("recover ink");
            assert_eq!(fs::read_to_string(recovered.join("ink.svg")).expect("recovered drawing"), remote);
            assert_eq!(page::load_page(&recovered).expect("words").body, "current words with assets");
            let asset = conflicts.iter().find(|c| c.original.file_name().is_some_and(|n| n == "report.bin")).expect("asset conflict");
            let recovered = recover(&notebook, asset, "Recovered attachment").expect("recover attachment");
            assert_eq!(fs::read(recovered.join("assets/nested/report.bin")).expect("incoming attachment"), b"remote attachment");
            assert_eq!(fs::read(page.join("assets/nested/report.bin")).expect("original remains"), b"local attachment");
        }
    }

    #[test]
    fn missing_originals_are_previewed_and_incoming_pages_can_still_be_recovered() {
        let (_temp, notebook, page) = setup("conflict-missing-original", PageFormat::Cmgfm);
        let incoming = incoming_page(&page, PageFormat::Cmgfm, "only the conflict remains");
        fs::remove_file(page.join("index.md")).expect("missing current page");
        let conflict = list(&notebook).expect("list").into_iter().find(|c| c.path == incoming).expect("incoming");
        assert!(conflict.can_recover);
        assert!(preview(&notebook, &conflict).expect("preview").0.contains("missing"));
        let recovered = recover(&notebook, &conflict, "Recovered missing page").expect("recover");
        assert_eq!(page::load_page(&recovered).expect("page").body, "only the conflict remains");
        assert!(!page.join("index.md").exists());
    }

    #[test]
    fn recovering_a_conflict_waits_for_an_unfinished_page_restore() {
        for format in PageFormat::ALL {
            let (_temp, notebook, page) = setup("conflict-pending-restore", format);
            fs::write(page.join("ink.svg"), ink("original drawing")).expect("original drawing");
            page::save_body(&page, "before interruption").expect("save and checkpoint");
            let checkpoint = page::versions(&page).expect("versions")[0].id.clone();
            incoming_page(&page, format, "incoming words");
            let conflict = list(&notebook).expect("list").remove(0);
            fs::write(page.join(".nocturne/restore.toml"), format!("backup = {checkpoint:?}\n")).expect("pending journal");
            fs::write(page.join("ink.svg"), ink("partially restored drawing")).expect("partial write");
            let before = file_tree(&notebook);

            let err = recover(&notebook, &conflict, "Recovered").expect_err("wait for rollback");
            assert!(err.to_string().contains("restore is unfinished"));
            assert_eq!(file_tree(&notebook), before);
            page::load_page(&page).expect("complete rollback");
            let recovered = recover(&notebook, &conflict, "Recovered").expect("recover after rollback");
            assert_eq!(fs::read_to_string(recovered.join("ink.svg")).expect("drawing"), ink("original drawing"));
        }
    }

    #[test]
    fn forged_paths_and_stale_digests_are_refused_without_creating_any_page() {
        let (temp, notebook, page) = setup("conflict-forged", PageFormat::Cmgfm);
        incoming_page(&page, PageFormat::Cmgfm, "incoming");
        let conflict = list(&notebook).expect("list").remove(0);
        let outside = temp.path().join("index.conflict-123.md");
        fs::write(&outside, "outside the notebook").expect("outside");
        let before = file_tree(&notebook);
        let mut forged = conflict.clone();
        forged.path = outside;
        assert!(preview(&notebook, &forged).is_err());
        assert!(recover(&notebook, &forged, "Forged").is_err());
        let mut forged = conflict.clone();
        forged.original = page.join("another.md");
        assert!(recover(&notebook, &forged, "Forged").is_err());
        let mut forged = conflict.clone();
        forged.digest = "0".repeat(64);
        assert!(recover(&notebook, &forged, "Stale").is_err());
        assert!(recover(&notebook, &conflict, "").is_err());
        assert_eq!(file_tree(&notebook), before);
    }

    #[test]
    fn invalid_pages_and_metadata_conflicts_remain_reviewable_without_recovery() {
        let (_temp, notebook, page) = setup("conflict-invalid-page", PageFormat::Html);
        fs::write(page.join("index.conflict-123.html"), b"not an HTML page").expect("invalid page");
        fs::write(page.join("_node.conflict-123.toml"), b"kind = page").expect("metadata conflict");
        let conflicts = list(&notebook).expect("list");
        assert_eq!(conflicts.len(), 2);
        for conflict in conflicts {
            assert!(!conflict.can_recover);
            assert!(preview(&notebook, &conflict).is_ok());
            assert!(recover(&notebook, &conflict, "Refused").is_err());
        }
    }

    #[test]
    fn text_previews_are_bounded_and_do_not_return_html_markup() {
        let (_temp, notebook, page) = setup("conflict-bounded-preview", PageFormat::Html);
        let content = format!("<p>{}</p>", "x".repeat(PREVIEW_BYTES + 100));
        incoming_page(&page, PageFormat::Html, &content);
        let conflict = list(&notebook).expect("list").remove(0);
        let (_, incoming) = preview(&notebook, &conflict).expect("preview");
        assert!(incoming.len() < PREVIEW_BYTES + 100);
        assert!(!incoming.contains("<p>"));
        assert!(incoming.contains("truncated"));
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_listed_followed_or_copied() {
        use std::os::unix::fs::symlink;
        let (temp, notebook, page) = setup("conflict-symlink", PageFormat::Cmgfm);
        let incoming = incoming_page(&page, PageFormat::Cmgfm, "incoming");
        let conflict = list(&notebook).expect("list").remove(0);
        let outside = temp.path().join("outside");
        fs::write(&outside, b"outside data").expect("outside");
        symlink(&outside, page.join("linked.conflict-123.md")).expect("conflict symlink");
        assert_eq!(list(&notebook).expect("skip symlink").len(), 1);
        fs::remove_file(&incoming).expect("remove incoming");
        symlink(&outside, &incoming).expect("incoming now symlink");
        assert!(preview(&notebook, &conflict).is_err());
        assert!(recover(&notebook, &conflict, "Refused").is_err());
        fs::remove_file(&incoming).expect("remove link");
        incoming_page(&page, PageFormat::Cmgfm, "incoming");
        let conflict = list(&notebook).expect("list").remove(0);
        symlink(&outside, page.join("assets/linked.bin")).expect("attachment symlink");
        assert!(recover(&notebook, &conflict, "Refused").is_err());
        assert_eq!(fs::read(outside).expect("outside unchanged"), b"outside data");
        let alias = notebook.with_file_name("notebook-alias");
        symlink(&notebook, &alias).expect("notebook symlink");
        assert!(list(&alias).is_err());
    }
}
