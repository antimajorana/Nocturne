//! Inspect one verified snapshot and recover a page or a single file as a
//! separate page. The caller selects an archive member, never a write path.
use super::*;
use crate::conflicts;
use nocturne_formats::templates;
use nocturne_model::names;
use nocturne_store::{assets, ops, page::MAX_PAGE_BYTES};

#[derive(Debug, Serialize)]
pub struct BackupContents {
    pub id: String,
    pub created: String,
    /// Identifies the reviewed manifest, including every file's checksum.
    pub digest: String,
    pub bytes: u64,
    pub files: Vec<BackupItem>,
}

#[derive(Debug, Serialize)]
pub struct BackupItem {
    pub path: String,
    pub bytes: u64,
    pub title: String,
    pub page: bool,
    pub attachment: bool,
}

fn manifest_digest(index: &Index) -> io::Result<String> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, index).map_err(zip_err)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn page_format(name: &str) -> Option<PageFormat> {
    let (parent, leaf) = name.rsplit_once('/')?;
    if parent.split('/').any(|part| part.eq_ignore_ascii_case("assets")) {
        return None;
    }
    PageFormat::ALL.into_iter().find(|f| f.file_name() == leaf)
}

fn page_title(zip: &mut ZipArchive<File>, path: &str, format: PageFormat) -> io::Result<String> {
    // Headers are near the front of a page. Do not load a large body solely
    // to show the title, or render archived HTML in the inspector.
    let mut header = Vec::new();
    zip.by_name(path).map_err(zip_err)?.take(8192).read_to_end(&mut header)?;
    let text = String::from_utf8_lossy(&header);
    let title = match format {
        PageFormat::Html => html::title(&text),
        PageFormat::Cmgfm => frontmatter::value(&frontmatter::split_front(&text).0, "title"),
    };
    Ok(title
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tree::UNTITLED_PAGE.to_owned())
        .chars()
        .filter(|c| !c.is_control())
        .take(ops::MAX_TITLE)
        .collect())
}

/// Check every archive member, including attachments, before offering any
/// recovery actions. No live page or attachment needs to exist at its old path.
pub fn inspect_backup(root: &Path, id: &str) -> io::Result<BackupContents> {
    let source = archive_path(&backup_dir(root, false)?, id)?;
    let (index, mut zip) = read_verified(&source, id)?;
    let digest = manifest_digest(&index)?;
    let mut bytes = 0;
    let mut files = Vec::with_capacity(index.files.len());
    for (path, record) in index.files {
        bytes += record.size;
        let format = page_format(&path);
        let title =
            if let Some(format) = format { page_title(&mut zip, &path, format)? } else { path.rsplit('/').next().unwrap_or(&path).to_owned() };
        let attachment = path.split('/').any(|part| part.eq_ignore_ascii_case("assets"));
        files.push(BackupItem { path, title, bytes: record.size, page: format.is_some(), attachment });
    }
    files.sort_by_key(|file| (!file.page, !file.attachment));
    Ok(BackupContents { id: index.id, created: index.created, digest, bytes, files })
}

fn recovery_notebook(root: &Path) -> io::Result<tree::NodeInfo> {
    notebook(root)?;
    tree::read_node(root).filter(|node| node.kind == NodeKind::Notebook && !node.id.trim().is_empty()).ok_or_else(|| bad("Notebook unavailable"))
}

fn check_notebook(root: &Path, expected: &str) -> io::Result<()> {
    if recovery_notebook(root)?.id != expected {
        return Err(bad("The notebook changed during recovery"));
    }
    Ok(())
}

/// Restore a single entry from the exact snapshot the user inspected. Page
/// entries include that page's ink and assets, never its subpages or history.
/// Other entries become an attachment on a new page in the notebook's format.
pub fn restore_item(root: &Path, id: &str, digest: &str, entry: &str, title: &str) -> io::Result<PathBuf> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > ops::MAX_TITLE || title.chars().any(char::is_control) {
        return Err(bad("A recovered page needs a title of 1 to 200 characters"));
    }
    // Verification can take a while. A notebook created at the old path
    // during the scan must never become the destination of this restore.
    let book = recovery_notebook(root)?;
    let source = archive_path(&backup_dir(root, false)?, id)?;
    let (index, mut zip) = read_verified(&source, id)?;
    if manifest_digest(&index)? != digest {
        return Err(bad("The backup changed. Inspect it again before restoring."));
    }
    let record = index.files.get(entry).ok_or_else(|| bad("Choose a file in this backup"))?;
    let mut metadata = String::new();
    zip.by_name("_node.toml").map_err(zip_err)?.take(1024 * 1024 + 1).read_to_string(&mut metadata)?;
    if metadata.len() > 1024 * 1024 || kv::parse(&metadata).get("id") != Some(&book.id) {
        return Err(bad("This backup belongs to a different notebook. Restore the notebook as a copy instead."));
    }
    let page_id = new_id();
    let stage = root.join(format!(".nocturne-recover-{page_id}"));
    check_notebook(root, &book.id)?;
    fs::create_dir(&stage)?;
    let result = (|| {
        let format = if let Some(format) = page_format(entry) {
            let prefix = entry.strip_suffix(format.file_name()).ok_or_else(|| bad("Invalid page path"))?;
            for (name, record) in &index.files {
                let Some(rel) = name.strip_prefix(prefix) else { continue };
                let leaf = rel.rsplit('/').next().unwrap_or(rel);
                if (rel.contains('/') && !rel.starts_with("assets/"))
                    || conflicts::original_name(leaf).is_some()
                    || PageFormat::ALL.iter().any(|other| other.file_name() == rel && *other != format)
                {
                    continue;
                }
                extract_verified(&mut zip, name, record, &stage.join(rel))?;
            }
            assign_page_identity(&stage, format, &page_id, title)?;
            format
        } else {
            let format = book.format.unwrap_or(PageFormat::DEFAULT);
            if record.size > assets::MAX_ASSET_BYTES {
                return Err(bad("This file exceeds the 512 MiB attachment limit. Restore the notebook as a copy instead."));
            }
            let name = names::safe_file_name(entry);
            let link = format!("assets/{name}");
            extract_verified(&mut zip, entry, record, &stage.join(&link))?;
            if assets::media_kind(&name) == assets::MediaKind::Other {
                assets::ensure_icon(&stage, &name).map_err(io::Error::other)?;
            }
            // Use a plain link even for media. Opening a recovered page must
            // never automatically render or launch the selected file.
            let now = iso_now();
            let text = match format {
                PageFormat::Html => {
                    html::replace_inner(&templates::html_page(Some(title), &page_id, 0, &now), &format!("<p><a href=\"{link}\">{name}</a></p>"))
                }
                PageFormat::Cmgfm => format!("{}[{name}]({link})\n", templates::markdown_page(Some(title), &page_id, 0, &now)),
            };
            write_synced(&stage.join(format.file_name()), &text)?;
            format
        };
        if !tree::read_node(&stage).is_some_and(|node| node.kind == NodeKind::Page && node.id == page_id && node.format == Some(format)) {
            return Err(bad("The recovered page failed verification"));
        }
        check_notebook(root, &book.id)?;
        let target = root.join(format!("{}-{page_id}", names::slug(title)));
        fs::create_dir(&target)?;
        if let Err(error) = check_notebook(root, &book.id).and_then(|()| publish_dir(&stage, &target, Some(format.file_name()))) {
            let _ = fs::remove_dir_all(&target);
            return Err(error);
        }
        Ok(target)
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

fn assign_page_identity(stage: &Path, format: PageFormat, id: &str, title: &str) -> io::Result<()> {
    let path = stage.join(format.file_name());
    if fs::metadata(&path)?.len() > MAX_PAGE_BYTES as u64 {
        return Err(bad("Page too large to restore safely"));
    }
    let text = fs::read_to_string(&path)?;
    conflicts::validate_page(format, &text)?;
    let page = tree::read_node(stage).ok_or_else(|| bad("Missing page metadata"))?;
    if page.id.is_empty() {
        return Err(bad("Missing page ID"));
    }
    let text = remap_links(&text, &BTreeMap::from([(page.id, id.to_owned())]));
    let text = conflicts::identity(format, &text, id, title);
    if text.len() > MAX_PAGE_BYTES {
        return Err(bad("The recovered page is too large"));
    }
    write_synced(&path, &text)?;
    let legacy = stage.join("_node.toml");
    if legacy.try_exists()? {
        if fs::metadata(&legacy)?.len() > 1024 * 1024 {
            return Err(bad("Page metadata too large"));
        }
        let mut metadata = kv::parse(&fs::read_to_string(&legacy)?);
        metadata.insert("id".into(), id.into());
        metadata.insert("title".into(), title.into());
        metadata.insert("kind".into(), "page".into());
        write_synced(&legacy, &kv::render(&metadata))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{Settings, page, testing::TempDir};

    fn notebook_with_page(format: PageFormat) -> (TempDir, PathBuf, PathBuf) {
        let temp = TempDir::new("recover-items");
        let settings = Settings::at(temp.path().join("settings.toml"));
        let root = ops::create_notebook(temp.path(), "Journal", Some(format), &settings).expect("book");
        let section = ops::create_node(&root, "Field", NodeKind::Section, None, &settings).expect("section");
        let note = ops::create_node(&section, "Notes", NodeKind::Page, Some(format), &settings).expect("page");
        ops::create_node(&note, "Child", NodeKind::Page, Some(format), &settings).expect("subpage");
        (temp, root, note)
    }

    #[test]
    fn inspect_restores_a_page_with_its_own_files_and_new_identity_after_deletion() {
        for format in PageFormat::ALL {
            let (_t, root, note) = notebook_with_page(format);
            let original = tree::read_node(&note).expect("note");
            let link = format!("nocturne:/journal/field/notes?id={}", original.id);
            let body = if format == PageFormat::Html { format!("<a href=\"{link}\">Self</a>") } else { format!("[Self]({link})") };
            page::save_body(&note, &body).expect("save");
            fs::write(note.join("ink.svg"), "<svg></svg>").expect("ink");
            fs::write(note.join("assets/index.html"), "attachment, not a page").expect("attachment");
            fs::write(note.join("assets/ink.conflict-123.svg"), "conflict").expect("conflict");
            fs::create_dir(note.join("assets/nested")).expect("nested");
            fs::write(note.join("assets/nested/picture.png"), [0, 1, 255]).expect("image");
            let snapshot = create_backup(&root, false).expect("backup");
            let info = inspect_backup(&root, &snapshot.id).expect("inspect");
            assert_eq!(info.files.iter().filter(|f| f.page).count(), 2);
            assert_eq!(info.bytes, info.files.iter().map(|f| f.bytes).sum::<u64>());
            let entry = info.files.iter().find(|f| f.page && f.title == "Notes").expect("main page");
            let asset = info.files.iter().find(|f| f.path.ends_with("/assets/index.html")).expect("file");
            assert!(!asset.page && asset.attachment);
            fs::remove_dir_all(root.join("field")).expect("removed original section");
            let restored = restore_item(&root, &snapshot.id, &info.digest, &entry.path, "Field notes").expect("restore");
            assert_eq!(restored.parent(), Some(root.as_path()));
            let copy = tree::read_node(&restored).expect("copy");
            assert_ne!(copy.id, original.id);
            assert_eq!(copy.title, "Field notes");
            let body = page::load_page(&restored).expect("page").body;
            assert!(body.contains(&format!("?id={}", copy.id)) && !body.contains(&original.id));
            assert_eq!(fs::read_to_string(restored.join("ink.svg")).expect("ink"), "<svg></svg>");
            assert_eq!(fs::read(restored.join("assets/nested/picture.png")).expect("image"), [0, 1, 255]);
            assert_eq!(fs::read_to_string(restored.join("assets/index.html")).expect("file"), "attachment, not a page");
            assert!(!restored.join("assets/ink.conflict-123.svg").exists());
            assert!(!restored.join("child").exists());
            assert!(!restored.join(".nocturne").exists());
            let second = restore_item(&root, &snapshot.id, &info.digest, &entry.path, "Field notes").expect("second copy");
            assert_ne!(second, restored);
            assert_ne!(copy.id, tree::read_node(&second).expect("another page").id);
            let file = restore_item(&root, &snapshot.id, &info.digest, &asset.path, "HTML file").expect("one file");
            let body = page::load_page(&file).expect("attachment page").body;
            assert!(body.contains("assets/index.html"));
            assert!(!body.contains("attachment, not a page"));
            assert!(!file.join("ink.svg").exists());
            assert!(!file.join("assets/nested").exists());
        }
    }

    #[test]
    fn corrupting_an_unselected_file_blocks_restore_without_publishing_anything() {
        let (_t, root, note) = notebook_with_page(PageFormat::Cmgfm);
        fs::write(note.join("assets/img.bin"), [1, 2, 3]).expect("asset");
        let snapshot = create_backup(&root, true).expect("backup");
        let info = inspect_backup(&root, &snapshot.id).expect("inspect");
        let page = info.files.iter().find(|f| f.page && f.title == "Notes").expect("page");
        let archive = archive_path(&backup_dir(&root, false).expect("backups"), &snapshot.id).expect("path");
        let (index, zip) = read_verified(&archive, &snapshot.id).expect("valid");
        drop(zip);
        let mut zip = ZipWriter::new(File::create(&archive).expect("replace"));
        for name in index.files.keys() {
            zip.start_file(name, SimpleFileOptions::default()).expect("entry");
            let bytes = if name.ends_with("img.bin") { vec![1, 2, 4] } else { fs::read(root.join(name)).expect("live file") };
            zip.write_all(&bytes).expect("file");
        }
        zip.start_file(INDEX, SimpleFileOptions::default()).expect("index");
        serde_json::to_writer(&mut zip, &index).expect("manifest");
        zip.finish().expect("finish");
        assert!(inspect_backup(&root, &snapshot.id).expect_err("corrupt").to_string().contains("checksum"));
        assert!(restore_item(&root, &snapshot.id, &info.digest, &page.path, "Copy").is_err());
        assert_eq!(fs::read_dir(&root).expect("book").count(), 3); // Metadata, section, hidden state.
        assert!(daily_due(&root).expect("damaged archive does not count"));
        assert_eq!(fs::read(note.join("assets/img.bin")).expect("original"), [1, 2, 3]);
    }

    #[test]
    fn reusing_a_notebook_path_cannot_redirect_a_reviewed_backup() {
        let (temp, root, _) = notebook_with_page(PageFormat::Cmgfm);
        let book = recovery_notebook(&root).expect("current notebook");
        let snapshot = create_backup(&root, false).expect("backup");
        let info = inspect_backup(&root, &snapshot.id).expect("inspect");
        let item = info.files.iter().find(|f| f.page).expect("page");
        let prior = temp.path().join("previous");
        fs::rename(&root, &prior).expect("move notebook away");
        let replacement = ops::create_notebook(temp.path(), "Journal", None, &Settings::at(temp.path().join("settings.toml"))).expect("replacement");
        assert_eq!(replacement, root);
        assert!(check_notebook(&root, &book.id).is_err());
        let archive = |dir: &Path, create| archive_path(&backup_dir(dir, create).expect("folder"), &snapshot.id).expect("path");
        fs::copy(archive(&prior, false), archive(&root, true)).expect("same reviewed archive on disk");
        let before = fs::read_dir(&root).expect("folder").count();
        let err = restore_item(&root, &snapshot.id, &info.digest, &item.path, "Recovered").expect_err("wrong notebook");
        assert!(err.to_string().contains("different notebook"));
        assert_eq!(fs::read_dir(&root).expect("unchanged").count(), before);
    }

    #[test]
    fn invalid_pages_and_titles_leave_no_partial_folders() {
        let (_t, root, note) = notebook_with_page(PageFormat::Html);
        let text = fs::read_to_string(note.join("index.html")).expect("read");
        fs::write(note.join("index.html"), text.replace("</body>", "")).expect("broken body");
        let snapshot = create_backup(&root, false).expect("backup");
        let info = inspect_backup(&root, &snapshot.id).expect("inspect");
        let entry = info.files.iter().find(|f| f.page && f.title == "Notes").expect("main page");
        let before = fs::read_dir(&root).expect("folder").count();
        for title in ["", "  ", "a\0b", &"x".repeat(201), "Valid title"] {
            assert!(restore_item(&root, &snapshot.id, &info.digest, &entry.path, title).is_err());
        }
        assert_eq!(fs::read_dir(&root).expect("unchanged").count(), before);
    }
}
