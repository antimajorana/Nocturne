//! Reversible, library-local whole-notebook deletion. Each receipt holds exactly one
//! directory, with its original name. No absolute path is serialized or trusted. A
//! single rename includes attachments, backups, history and the page recycle bin.
use crate::{NodeKind, Result, StoreError, ops, recycle::Recycled, tree};
use nocturne_model::{id::new_id, time::iso_from_secs};
use std::fs;
use std::path::{Path, PathBuf};

const BIN: &str = ".nocturne-notebook-trash";

/// Prevent ordinary open/edit commands from operating on a deleted notebook.
pub fn contains(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|relative| relative.starts_with(BIN))
}

fn folder(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_dir() => Ok(true),
        Ok(_) => Err(StoreError::invalid("the notebook trash folder must be a directory, not a link")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(StoreError::io("inspect", path, e)),
    }
}

fn notebook(path: &Path) -> Result<String> {
    let name = tree::folder_name(path);
    if name.starts_with('.') || name == "assets" || !folder(path)? || !fs::symlink_metadata(path.join("_node.toml")).is_ok_and(|m| m.is_file()) {
        return Err(StoreError::invalid("a regular notebook folder is required"));
    }
    tree::read_node(path)
        .filter(|n| n.kind == NodeKind::Notebook)
        .map(|n| n.title)
        .ok_or_else(|| StoreError::invalid("a regular notebook folder is required"))
}

/// Move one direct child of the active library to Trash. A failure never falls
/// back to a copy or permanent removal, including for external notebooks.
pub fn trash(root: &Path, path: &Path) -> Result<String> {
    if path.parent() != Some(root) {
        return Err(StoreError::invalid("only a notebook directly in the library can move to Trash"));
    }
    notebook(path)?;
    let bin = root.join(BIN);
    if !folder(&bin)? {
        fs::create_dir(&bin).map_err(|e| StoreError::io("create", &bin, e))?;
    }
    let id = new_id();
    let receipt = bin.join(&id);
    let name = path.file_name().ok_or_else(|| StoreError::invalid("missing notebook name"))?;
    fs::create_dir(&receipt).map_err(|e| StoreError::io("create", &receipt, e))?;
    if let Err(e) = fs::rename(path, receipt.join(name)) {
        let _ = fs::remove_dir(&receipt);
        return Err(StoreError::io("move to Trash", path, e));
    }
    Ok(id)
}

fn valid(id: &str) -> bool {
    id.len() == 20 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn receipt(bin: &Path, id: &str) -> Result<Option<PathBuf>> {
    if !valid(id) {
        return Err(StoreError::invalid("invalid notebook receipt"));
    }
    let dir = bin.join(id);
    if !folder(&dir)? {
        return Ok(None);
    }
    let mut item = None;
    for entry in fs::read_dir(&dir).map_err(|e| StoreError::io("open", &dir, e))? {
        let entry = entry.map_err(|e| StoreError::io("read", &dir, e))?;
        let kind = entry.file_type().map_err(|e| StoreError::io("inspect", &entry.path(), e))?;
        // File managers may leave metadata here. Purge only removes the
        // notebook directory, never these other files or their parent.
        if kind.is_file() {
            continue;
        }
        if !kind.is_dir() || item.is_some() {
            return Err(StoreError::invalid("unexpected contents in notebook trash"));
        }
        item = Some(entry.path());
    }
    Ok(item)
}

/// Occupied names are reserved even when no notebook remains open. Used by
/// creation and sync to avoid silently replacing a notebook that is in Trash.
pub fn reserved_names(root: &Path) -> Result<Vec<String>> {
    Ok(receipts(root)?.into_iter().map(|(_, p)| tree::folder_name(&p)).collect())
}

/// Directory roots for read-only identity checks during sync. A page may
/// have moved to one of these notebooks before the move reached Drive.
pub fn notebook_roots(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(receipts(root)?.into_iter().map(|(_, path)| path).collect())
}

fn receipts(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let bin = root.join(BIN);
    if !folder(&bin)? {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(&bin).map_err(|e| StoreError::io("open", &bin, e))? {
        let id = entry.map_err(|e| StoreError::io("read", &bin, e))?.file_name().to_string_lossy().into_owned();
        if valid(&id)
            && let Some(path) = receipt(&bin, &id)?
        {
            out.push((id, path));
        }
    }
    Ok(out)
}

/// Read only notebook metadata, never every page and attachment in Trash.
pub fn list(root: &Path) -> Result<Vec<Recycled>> {
    let mut out = Vec::new();
    for (id, path) in receipts(root)? {
        // The first 16 hex digits of a store ID are epoch nanoseconds.
        let seconds = u64::from_str_radix(&id[..16], 16).unwrap_or_default() / 1_000_000_000;
        out.push(Recycled { id, title: notebook(&path)?, deleted: iso_from_secs(seconds as i64), count: 1 });
    }
    out.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(out)
}

fn checked(root: &Path, id: &str) -> Result<PathBuf> {
    let bin = root.join(BIN);
    if folder(&bin)?
        && let Some(item) = receipt(&bin, id)?
    {
        notebook(&item)?;
        return Ok(item);
    }
    Err(StoreError::NotFound("deleted notebook".into()))
}

/// Restore this receipt without overwriting even a case-only name collision.
pub fn restore(root: &Path, id: &str) -> Result<PathBuf> {
    let item = checked(root, id)?;
    let name = item.file_name().ok_or_else(|| StoreError::invalid("missing notebook name"))?;
    let dest = root.join(name);
    if ops::page_return_target(&dest, false)?.is_none() {
        return Err(StoreError::io("restore", &dest, std::io::ErrorKind::AlreadyExists.into()));
    }
    fs::rename(&item, &dest).map_err(|e| StoreError::io("restore", &dest, e))?;
    let _ = fs::remove_dir(root.join(BIN).join(id));
    Ok(dest)
}

/// Remove only the confirmed notebook. Never recursively remove a receipt.
pub fn purge(root: &Path, id: &str) -> Result<()> {
    let item = checked(root, id)?;
    ops::remove_tree(&item).map_err(|e| StoreError::io("purge", &item, e))?;
    let _ = fs::remove_dir(root.join(BIN).join(id));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Settings, recycle, testing::TempDir};

    #[test]
    fn notebook_trash_preserves_metadata_history_and_recycled_items() {
        let temp = TempDir::new("notebook-trash-restore");
        let root = temp.path();
        let settings = Settings::at(root.join("settings.toml"));
        let nb = ops::create_notebook(root, "Research", None, &settings).expect("notebook");
        let page = ops::create_node(&nb, "Page", NodeKind::Page, None, &settings).expect("page");
        let original = tree::read_node(&page).expect("metadata");
        fs::write(page.join("assets/note.txt"), "notes").expect("attachment");
        let (_, recycled) = recycle::delete_with_receipt(&nb, &page).expect("recycle");
        let backup = nb.join(".nocturne/backups/book.zip");
        fs::create_dir_all(backup.parent().expect("parent")).expect("backup folder");
        fs::write(&backup, "archived data").expect("backup");
        assert!(trash(root, root).is_err());
        let id = trash(root, &nb).expect("trash");
        assert!(tree::load_notebooks(root).is_empty());
        fs::write(root.join(BIN).join(&id).join(".DS_Store"), b"metadata").expect("file manager metadata");
        assert_eq!(list(root).expect("trash")[0].title, "Research");
        let newer = ops::create_notebook(root, "Research", None, &settings).expect("replacement");
        assert_ne!(newer, nb);
        fs::create_dir(root.join("RESEARCH")).expect("collision");
        assert!(restore(root, &id).is_err());
        fs::remove_dir(root.join("RESEARCH")).expect("free destination");
        assert_eq!(restore(root, &id).expect("restore"), nb);
        assert!(list(root).expect("trash").is_empty());
        assert_eq!(fs::read_to_string(&backup).expect("backup"), "archived data");
        recycle::restore(&nb, &recycled).expect("restore page");
        assert_eq!(tree::read_node(&page).expect("metadata"), original);
        assert_eq!(fs::read_to_string(page.join("assets/note.txt")).expect("attachment"), "notes");
        let id = trash(root, &nb).expect("trash");
        assert!(purge(root, "../research").is_err());
        purge(root, &id).expect("purge");
        assert!(list(root).expect("empty").is_empty());
        assert!(newer.join("_node.toml").exists());
    }

    #[cfg(unix)]
    #[test]
    fn notebook_trash_refuses_links_outside_and_inside_receipts() {
        use std::os::unix::fs::symlink;
        let temp = TempDir::new("notebook-trash-links");
        let root = temp.path();
        let settings = Settings::at(root.join("settings.toml"));
        let nb = ops::create_notebook(root, "Own", None, &settings).expect("notebook");
        let outside = TempDir::new("notebook-trash-external");
        let other = ops::create_notebook(outside.path(), "Other", None, &settings).expect("external notebook");
        assert!(trash(root, &other).is_err());
        symlink(outside.path(), root.join(BIN)).expect("link bin");
        assert!(trash(root, &nb).is_err());
        fs::remove_file(root.join(BIN)).expect("unlink");
        let id = trash(root, &nb).expect("trash");
        let receipt = root.join(BIN).join(&id);
        fs::rename(receipt.join("own"), &nb).expect("move notebook out of receipt");
        symlink(&other, receipt.join("other")).expect("link receipt");
        assert!(purge(root, &id).is_err());
        assert!(restore(root, &id).is_err());
        assert!(other.join("_node.toml").is_file());
    }
}
