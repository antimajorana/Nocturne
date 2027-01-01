//! Creating, renaming and deleting nodes.

use crate::error::{Result, StoreError};
use crate::page::{with_id, write_atomic};
use crate::settings::{FormatSource, Settings};
use crate::tree::{self, child_dirs, page_file, read_node};
use nocturne_formats::{frontmatter, html, templates};
use nocturne_model::{NodeColor, NodeKind, PageFormat, id::new_id, kv, names, time::iso_now};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_TITLE: usize = 200;

/// The format for a new page under `start`: explicit choice, then the nearest
/// `_node.toml` that sets a format (stopping at the notebook), then the global
/// setting, then the built-in default.
pub fn effective_format(start: Option<&Path>, explicit: Option<PageFormat>, settings: &Settings) -> (PageFormat, FormatSource) {
    if let Some(f) = explicit {
        return (f, FormatSource::Explicit);
    }
    let mut cur = start;
    while let Some(dir) = cur {
        if let Ok(text) = fs::read_to_string(dir.join("_node.toml")) {
            let map = kv::parse(&text);
            if let Some(f) = map.get("format").and_then(|v| PageFormat::parse(v).ok()) {
                return (f, FormatSource::Tree);
            }
            if map.get("kind").map(String::as_str) == Some("notebook") {
                break;
            }
        }
        cur = dir.parent();
    }
    settings.global_format()
}

fn clean_title(title: &str) -> Result<String> {
    let t = title.trim();
    if t.is_empty() {
        return Err(StoreError::invalid("a title is needed"));
    }
    if t.chars().count() > MAX_TITLE {
        return Err(StoreError::invalid(format!("a title cannot be longer than {MAX_TITLE} characters")));
    }
    if t.chars().any(char::is_control) {
        return Err(StoreError::invalid("a title cannot contain control characters"));
    }
    Ok(t.to_string())
}

/// A folder path under `parent` that does not exist yet, ignoring case, so two
/// pages titled "Notes" and "notes" never collide on Windows or macOS.
pub(crate) fn unique_child(parent: &Path, base: &str) -> PathBuf {
    unique_child_except(parent, base, Vec::new())
}

fn unique_child_except(parent: &Path, base: &str, reserved: Vec<String>) -> PathBuf {
    let mut taken: HashSet<String> = match fs::read_dir(parent) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_lowercase()).collect(),
        Err(_) => HashSet::new(),
    };
    taken.extend(reserved.into_iter().map(|n| n.to_lowercase()));
    let mut name = base.to_string();
    let mut n = 2;
    while taken.contains(&name.to_lowercase()) {
        name = format!("{base}-{n}");
        n += 1;
    }
    parent.join(name)
}

fn node_file(kind: NodeKind, title: &str, id: &str, order: Option<u32>, format: Option<PageFormat>) -> String {
    let mut s = format!("kind = {}\ntitle = {}\nid = {}\n", kv::quote(kind.id()), kv::quote(title), kv::quote(id));
    if let Some(f) = format {
        s.push_str(&format!("format = {}\n", kv::quote(f.id())));
    }
    if let Some(o) = order {
        s.push_str(&format!("order = {o}\n"));
    }
    s.push_str(&format!("created = {}\n", kv::quote(&iso_now())));
    s
}

/// Creates a notebook folder inside `root`. The notebook records its own effective
/// default format so it behaves the same on a machine with other settings.
pub fn create_notebook(root: &Path, title: &str, explicit: Option<PageFormat>, settings: &Settings) -> Result<PathBuf> {
    let title = clean_title(title)?;
    fs::create_dir_all(root).map_err(|e| StoreError::io("create", root, e))?;
    let dir = unique_child_except(root, &names::slug(&title), crate::notebook_trash::reserved_names(root)?);
    let (format, _) = effective_format(None, explicit, settings);
    fs::create_dir(&dir).map_err(|e| StoreError::io("create", &dir, e))?;
    if let Err(e) = fs::write(dir.join("_node.toml"), node_file(NodeKind::Notebook, &title, &new_id(), None, Some(format))) {
        let _ = fs::remove_dir_all(&dir);
        return Err(StoreError::io("write", &dir.join("_node.toml"), e));
    }
    Ok(dir)
}

/// Turns an existing, empty folder into a notebook in place. The folder is left alone if it
/// already contains anything, so opening an ordinary folder cannot absorb its files.
pub fn initialize_notebook(dir: &Path, title: &str, explicit: Option<PageFormat>, settings: &Settings) -> Result<PathBuf> {
    let title = clean_title(title)?;
    if !dir.is_dir() {
        return Err(StoreError::NotFound(dir.display().to_string()));
    }
    let mut entries = fs::read_dir(dir).map_err(|e| StoreError::io("read", dir, e))?;
    if entries.next().is_some() {
        return Err(StoreError::invalid(format!("{} is not an empty folder", dir.display())));
    }
    let (format, _) = effective_format(None, explicit, settings);
    let file = dir.join("_node.toml");
    let node = node_file(NodeKind::Notebook, &title, &new_id(), None, Some(format));
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&file).map_err(|e| StoreError::io("create", &file, e))?;
    use std::io::Write;
    if let Err(e) = output.write_all(node.as_bytes()) {
        drop(output);
        let _ = fs::remove_file(&file);
        return Err(StoreError::io("write", &file, e));
    }
    Ok(dir.to_path_buf())
}

/// Creates a section group, section or page inside `parent`. The parent must be a
/// notebook, section group, section or page that may contain `kind`.
///
/// A page is created in `explicit` format, or the format from `effective_format`. A
/// section group or section is a folder with a `_node.toml`; `explicit` there sets the
/// default format for pages below it.
pub fn create_node(parent: &Path, title: &str, kind: NodeKind, explicit: Option<PageFormat>, settings: &Settings) -> Result<PathBuf> {
    create_node_at(parent, title, kind, explicit, settings, None)
}

/// The same, with a place in the order of its siblings. Siblings are numbered ten apart, so
/// a new node can be slipped between two of them by asking for the number in between.
pub fn create_node_at(
    parent: &Path,
    title: &str,
    kind: NodeKind,
    explicit: Option<PageFormat>,
    settings: &Settings,
    want_order: Option<u32>,
) -> Result<PathBuf> {
    let title = clean_title(title)?;
    create_node_inner(parent, &title, kind, explicit, settings, want_order, PageStart::Dated(Some(&title)))
}

/// A page with no title of its own: the "Add Page" case. The folder is still named from
/// `tree::UNTITLED_PAGE`, the way a page always needs some name, but nothing is written
/// into its head. The tree, the page list and the window's title bar show
/// `tree::UNTITLED_PAGE` as a stand-in for it, the way OneNote calls a page that with
/// nothing typed in it "Untitled Page", and the title area on the page itself is drawn
/// blank. The page stops being untitled the moment a title is written in, however short;
/// see `set_title`.
pub fn create_untitled_page(parent: &Path, explicit: Option<PageFormat>, want_order: Option<u32>, settings: &Settings) -> Result<PathBuf> {
    create_node_inner(parent, tree::UNTITLED_PAGE, NodeKind::Page, explicit, settings, want_order, PageStart::Dated(None))
}

/// A handwriting page retains the creation time in its metadata without adding a text block.
pub fn create_blank_page(parent: &Path, explicit: Option<PageFormat>, want_order: Option<u32>, settings: &Settings) -> Result<PathBuf> {
    create_node_inner(parent, tree::UNTITLED_PAGE, NodeKind::Page, explicit, settings, want_order, PageStart::Blank)
}

#[derive(Clone, Copy)]
enum PageStart<'a> {
    Dated(Option<&'a str>),
    Blank,
}

/// Demotes a page beneath its preceding page sibling. The page folder and everything in it
/// move together; the remaining siblings are compacted without changing their order.
pub fn make_subpage(path: &Path) -> Result<PathBuf> {
    let page = canonical_page(path)?;
    let parent = page.parent().ok_or_else(|| StoreError::invalid("a page has no parent"))?;
    let siblings = node_children(parent);
    let index = siblings.iter().position(|sibling| sibling == &page).ok_or_else(|| StoreError::invalid("the page is not in its parent's tree"))?;
    let previous = index
        .checked_sub(1)
        .and_then(|previous| siblings.get(previous))
        .ok_or_else(|| StoreError::invalid("there is no preceding page to make this a subpage of"))?;
    if !read_node(previous).is_some_and(|info| info.kind == NodeKind::Page) {
        return Err(StoreError::invalid("the preceding sibling is not a page"));
    }
    let target_parent = previous.clone();
    let mut target_order = node_children(&target_parent);
    target_order.push(page.clone());
    let target_name = unique_child(&target_parent, &tree::folder_name(&page));
    fs::rename(&page, &target_name).map_err(|e| StoreError::io("move page", &target_name, e))?;
    compact_orders(parent)?;
    compact_orders_in_order(&target_order, &page, &target_name)?;
    Ok(target_name)
}

/// Promotes a subpage to its grandparent, immediately after its former parent.
pub fn promote_subpage(path: &Path) -> Result<PathBuf> {
    let page = canonical_page(path)?;
    let parent = page.parent().ok_or_else(|| StoreError::invalid("a page has no parent"))?.to_path_buf();
    if !read_node(&parent).is_some_and(|info| info.kind == NodeKind::Page) {
        return Err(StoreError::invalid("this page is not a subpage"));
    }
    let target_parent = parent.parent().ok_or_else(|| StoreError::invalid("the parent page has no parent"))?.to_path_buf();
    if !read_node(&target_parent).is_some_and(|info| info.kind.may_contain().contains(&NodeKind::Page)) {
        return Err(StoreError::invalid("the subpage cannot be promoted to this parent"));
    }
    let siblings = node_children(&target_parent);
    let parent_index =
        siblings.iter().position(|sibling| sibling == &parent).ok_or_else(|| StoreError::invalid("the parent page is not in its parent's tree"))?;
    let mut desired = siblings;
    desired.insert(parent_index + 1, page.clone());
    let target_name = unique_child(&target_parent, &tree::folder_name(&page));
    fs::rename(&page, &target_name).map_err(|e| StoreError::io("move page", &target_name, e))?;
    compact_orders(&parent)?;
    compact_orders_in_order(&desired, &page, &target_name)?;
    Ok(target_name)
}

/// Whether a node of `kind` may go into `dest`, as Move or Copy puts it (issue #167): a page
/// into a section (or under a page, as a subpage), a section into a notebook or a section group,
/// a section group into a notebook or another group. Never into itself or anything inside it.
fn check_destination(path: &Path, dest: &Path) -> Result<NodeKind> {
    let kind = read_node(path).map(|n| n.kind).ok_or_else(|| StoreError::invalid("only a page, section or section group can be moved or copied"))?;
    if kind == NodeKind::Notebook {
        return Err(StoreError::invalid("a notebook cannot be moved into another one"));
    }
    let into =
        read_node(dest).map(|n| n.kind).ok_or_else(|| StoreError::invalid("the destination is not a notebook, section group, section or page"))?;
    if !into.may_contain().contains(&kind) {
        return Err(StoreError::invalid(format!("a {} cannot hold a {}", into.label().to_lowercase(), kind.label().to_lowercase())));
    }
    if dest.starts_with(path) {
        return Err(StoreError::invalid("a page or section cannot go inside itself"));
    }
    Ok(kind)
}

/// Moves a page (with its subpages, files and ink), a section or a section group into another
/// parent, last among the nodes there, as OneNote's Move does (issue #167). A folder of the same
/// name there is not overwritten: the moved one gets the next free name. Returns its new place.
pub fn move_node(path: &Path, dest: &Path) -> Result<PathBuf> {
    let path = fs::canonicalize(path).map_err(|e| StoreError::io("open", path, e))?;
    let dest = fs::canonicalize(dest).map_err(|e| StoreError::io("open", dest, e))?;
    check_destination(&path, &dest)?;
    if path.parent() == Some(dest.as_path()) {
        return Ok(path);
    }
    let order = next_order(&dest);
    let target = unique_child(&dest, &tree::folder_name(&path));
    relocate_node(&path, &target, order)?;
    // Keep the source siblings' order numbers and leave room for future insertions.
    Ok(target)
}

// A relative symlink can resolve to unrelated contents after a rename. Check the
// complete subtree before moving it, including page indices and attachments.
fn validate_move_tree(root: &Path) -> Result<()> {
    for entry in fs::read_dir(root).map_err(|e| StoreError::io("read", root, e))? {
        let entry = entry.map_err(|e| StoreError::io("read", root, e))?;
        let kind = entry.file_type().map_err(|e| StoreError::io("read", &entry.path(), e))?;
        if kind.is_dir() {
            validate_move_tree(&entry.path())?;
        } else if !kind.is_file() {
            return Err(StoreError::invalid("cannot move a notebook item containing a symbolic link or special file"));
        }
    }
    Ok(())
}

fn relocate_node(path: &Path, target: &Path, order: u32) -> Result<()> {
    validate_move_tree(path)?;
    match fs::rename(path, target) {
        Ok(()) => {
            if let Err(error) = set_node_order(target, order) {
                fs::rename(target, path).map_err(|e| StoreError::io("restore after failed move", target, e))?;
                return Err(error);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_and_remove_tree(path, target, order)?;
        }
        Err(e) => return Err(StoreError::io("move", target, e)),
    }
    Ok(())
}

/// The exact former path, or a proposed unused sibling when a collision was confirmed.
/// Case-insensitive checks keep a restore portable to a case-insensitive sync client.
pub fn page_return_target(original: &Path, allow_alternate: bool) -> Result<Option<PathBuf>> {
    let parent = original.parent().ok_or_else(|| StoreError::invalid("the original page has no parent"))?;
    let name = tree::folder_name(original);
    if name.is_empty() {
        return Err(StoreError::invalid("the original page has no folder name"));
    }
    let occupied = fs::read_dir(parent)
        .map_err(|e| StoreError::io("read", parent, e))?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().to_lowercase()))
        .collect::<std::io::Result<HashSet<_>>>()
        .map_err(|e| StoreError::io("read", parent, e))?;
    if !occupied.contains(&name.to_lowercase()) {
        return Ok(Some(original.to_path_buf()));
    }
    Ok(allow_alternate.then(|| unique_child(parent, &names::slug(&name))))
}

/// Returns a page to a previously chosen path and restores its position in that section.
pub fn return_moved_page(path: &Path, target: &Path, order: u32) -> Result<()> {
    let path = canonical_page(path)?;
    let parent = target.parent().ok_or_else(|| StoreError::invalid("the original page has no parent"))?;
    check_destination(&path, parent)?;
    if page_return_target(target, false)?.is_none() {
        return Err(StoreError::invalid("the original location is occupied"));
    }
    relocate_node(&path, target, order)
}

// A crossing between physical volumes is rare, and a large file can change as
// it is copied. Compare bytes in bounded chunks once the source is out of the
// live tree. The browser only has one in-memory filesystem.
#[cfg(not(target_arch = "wasm32"))]
fn verify_move_copy(source: &Path, copy: &Path) -> std::io::Result<()> {
    use std::io::{BufRead, BufReader};
    let changed = || std::io::Error::other("source changed during the move");
    let mut remaining = fs::read_dir(copy)?.map(|e| e.map(|e| e.file_name())).collect::<std::io::Result<HashSet<_>>>()?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let other = copy.join(&name);
        if !remaining.remove(&name) {
            return Err(changed());
        }
        let a = entry.file_type()?;
        let b = fs::symlink_metadata(&other)?;
        if a.is_dir() && b.is_dir() {
            verify_move_copy(&entry.path(), &other)?;
        } else if a.is_file() && b.is_file() {
            let mut left = BufReader::new(fs::File::open(entry.path())?);
            let mut right = BufReader::new(fs::File::open(other)?);
            loop {
                let one = left.fill_buf()?;
                let two = right.fill_buf()?;
                let n = one.len().min(two.len());
                if (n == 0 && one.len() != two.len()) || one[..n] != two[..n] {
                    return Err(changed());
                }
                if n == 0 {
                    break;
                }
                left.consume(n);
                right.consume(n);
            }
        } else {
            return Err(changed());
        }
    }
    if remaining.is_empty() { Ok(()) } else { Err(changed()) }
}

fn copy_and_remove_tree(from: &Path, to: &Path, order: u32) -> Result<()> {
    let source_parent = from.parent().ok_or_else(|| StoreError::invalid("the source has no parent"))?;
    let name = from.file_name().ok_or_else(|| StoreError::invalid("the source has no folder name"))?;
    let target_parent = to.parent().ok_or_else(|| StoreError::invalid("the target has no parent"))?;
    // The hidden folders share a transaction id. Keep the original folder name
    // inside the source staging directory so interrupted moves can be recovered.
    let id = new_id();
    let staged_copy = target_parent.join(format!(".nocturne-move-{id}-copy"));
    let holding = source_parent.join(format!(".nocturne-move-{id}-source"));
    let staged_source = holding.join(name);
    copy_tree(from, &staged_copy).map_err(|e| StoreError::io("copy", &staged_copy, e))?;
    if let Err(error) = fs::create_dir(&holding) {
        let _ = remove_tree(&staged_copy);
        return Err(StoreError::io("prepare move", &holding, error));
    }
    if let Err(error) = fs::rename(from, &staged_source) {
        let _ = fs::remove_dir(&holding);
        let _ = remove_tree(&staged_copy);
        return Err(StoreError::io("stage source for move", from, error));
    }
    let publish = || {
        #[cfg(not(target_arch = "wasm32"))]
        verify_move_copy(&staged_source, &staged_copy).map_err(|e| StoreError::io("verify move", from, e))?;
        set_node_order(&staged_copy, order)?;
        if page_return_target(to, false)?.is_none() {
            return Err(StoreError::invalid("the move destination is occupied"));
        }
        fs::rename(&staged_copy, to).map_err(|e| StoreError::io("publish move", to, e))
    };
    if let Err(error) = publish() {
        fs::rename(&staged_source, from).map_err(|e| StoreError::io("restore source after failed move", &staged_source, e))?;
        let _ = fs::remove_dir(&holding);
        let _ = remove_tree(&staged_copy);
        return Err(error);
    }
    if let Err(error) = remove_tree(&holding) {
        log::warn!("Move completed, but the staged source at {} could not be removed: {error}", holding.display());
    }
    Ok(())
}

/// Copies a page (with its subpages, files and ink), a section or a section group into another
/// parent, last among the nodes there, as OneNote's Copy does (issue #167). Every node in the
/// copy gets an id of its own, so a link to the original still finds the original.
pub fn copy_node(path: &Path, dest: &Path) -> Result<PathBuf> {
    let path = fs::canonicalize(path).map_err(|e| StoreError::io("open", path, e))?;
    let dest = fs::canonicalize(dest).map_err(|e| StoreError::io("open", dest, e))?;
    check_destination(&path, &dest)?;
    let order = next_order(&dest);
    let target = unique_child(&dest, &tree::folder_name(&path));
    copy_tree(&path, &target).map_err(|e| StoreError::io("copy", &target, e))?;
    if let Err(e) = renew_ids(&target).and_then(|()| set_node_order(&target, order)) {
        let _ = remove_tree(&target);
        return Err(e);
    }
    Ok(target)
}

/// Place a page in a new section without leaving an empty section if the transfer fails.
pub fn transfer_page_to_new_section(
    page: &Path,
    parent: &Path,
    title: &str,
    settings: &Settings,
    transfer: fn(&Path, &Path) -> Result<PathBuf>,
) -> Result<PathBuf> {
    if read_node(page).is_none_or(|node| node.kind != NodeKind::Page) {
        return Err(StoreError::invalid("only a page can go into a new section"));
    }
    let section = create_node(parent, title, NodeKind::Section, None, settings)?;
    let result = transfer(page, &section);
    if result.is_err()
        && fs::read_dir(&section).is_ok_and(|mut entries| {
            entries.next().is_some_and(|entry| entry.is_ok_and(|entry| entry.file_name() == "_node.toml")) && entries.next().is_none()
        })
    {
        let _ = fs::remove_file(section.join("_node.toml"));
        let _ = fs::remove_dir(&section);
    }
    result
}

/// The order that puts a node last among `parent`'s children.
fn next_order(parent: &Path) -> u32 {
    node_children(parent).iter().filter_map(|c| read_node(c).map(|n| n.order)).max().unwrap_or(0).saturating_add(10)
}

/// Copies a folder, cleaning up a partial copy only after creating its destination.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir(to)?;
    let result = copy_tree_contents(from, to);
    if result.is_err() {
        let _ = remove_tree(to);
    }
    result
}

fn copy_tree_contents(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            fs::create_dir(&target)?;
            copy_tree_contents(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        } else {
            return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, format!("cannot copy {}", entry.path().display())));
        }
    }
    Ok(())
}

/// Gives the node at `dir` and every node inside it a new id.
fn renew_ids(dir: &Path) -> Result<()> {
    if let Some((format, file)) = page_file(dir) {
        let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
        write_atomic(&file, &with_id(format, &text, &new_id()))?;
    } else if dir.join("_node.toml").is_file() {
        let file = dir.join("_node.toml");
        let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
        let line = format!("id = {}", kv::quote(&new_id()));
        let updated = if text.lines().any(|l| l.trim_start().starts_with("id =")) {
            kv::replace_line(&text, "id =", &line)
        } else {
            format!("{}\n{line}\n", text.trim_end())
        };
        write_atomic(&file, &updated)?;
    }
    for child in node_children(dir) {
        renew_ids(&child)?;
    }
    Ok(())
}

/// Moves a page one place among its siblings. Crossing a non-page sibling is refused so a
/// page cannot jump over a section or group.
pub fn move_page(path: &Path, up: bool) -> Result<PathBuf> {
    let page = canonical_page(path)?;
    let parent = page.parent().ok_or_else(|| StoreError::invalid("a page has no parent"))?;
    let mut siblings = node_children(parent);
    let index = siblings.iter().position(|sibling| sibling == &page).ok_or_else(|| StoreError::invalid("the page is not in its parent's tree"))?;
    let adjacent = if up { index.checked_sub(1) } else { index.checked_add(1).filter(|next| *next < siblings.len()) }
        .ok_or_else(|| StoreError::invalid("the page is already at that end of the list"))?;
    if !read_node(&siblings[adjacent]).is_some_and(|info| info.kind == NodeKind::Page) {
        return Err(StoreError::invalid("a page cannot be moved past a non-page sibling"));
    }
    siblings.swap(index, adjacent);
    for (position, sibling) in siblings.iter().enumerate() {
        set_node_order(sibling, u32::try_from(position).unwrap_or(u32::MAX).saturating_add(1).saturating_mul(10))?;
    }
    Ok(page)
}

fn canonical_page(path: &Path) -> Result<PathBuf> {
    let page = fs::canonicalize(path).map_err(|e| StoreError::io("open", path, e))?;
    if !read_node(&page).is_some_and(|info| info.kind == NodeKind::Page) {
        return Err(StoreError::invalid("the selected node is not a page"));
    }
    Ok(page)
}

/// Renumbers the pages of `parent` ten apart, keeping their order, so there is room to put a page between any two.
pub fn renumber_children(parent: &Path) -> Result<()> {
    compact_orders(parent)
}

fn compact_orders(parent: &Path) -> Result<()> {
    let children = node_children(parent);
    for (index, child) in children.iter().enumerate() {
        set_node_order(child, u32::try_from(index).unwrap_or(u32::MAX).saturating_add(1).saturating_mul(10))?;
    }
    Ok(())
}

fn node_children(parent: &Path) -> Vec<PathBuf> {
    child_dirs(parent).into_iter().filter(|child| read_node(child).is_some()).collect()
}

fn compact_orders_in_order(before_move: &[PathBuf], moved_before: &Path, moved_after: &Path) -> Result<()> {
    for (index, child) in before_move.iter().enumerate() {
        let path = if child == moved_before { moved_after } else { child };
        set_node_order(path, u32::try_from(index).unwrap_or(u32::MAX).saturating_add(1).saturating_mul(10))?;
    }
    Ok(())
}

fn set_node_order(path: &Path, order: u32) -> Result<()> {
    if let Some((format, file)) = page_file(path) {
        let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
        let updated = match format {
            PageFormat::Html => html::set_meta(&text, "nocturne:order", &order.to_string()),
            PageFormat::Cmgfm => {
                let (front, body) = frontmatter::split_front(&text);
                format!("{}{body}", frontmatter::set_value(&front, "order", &order.to_string()))
            }
        };
        return write_atomic(&file, &updated);
    }
    let file = path.join("_node.toml");
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let prefix = "order =";
    let updated = if text.lines().any(|line| line.trim_start().starts_with(prefix)) {
        kv::replace_line(&text, prefix, &format!("order = {order}"))
    } else {
        format!("{}{newline}order = {order}{newline}", text.trim_end(), newline = if text.contains("\r\n") { "\r\n" } else { "\n" })
    };
    write_atomic(&file, &updated)
}

/// Set up the page body and metadata before the first write, so an empty canvas never
/// acquires a spurious saved version containing a timestamp.
fn create_node_inner(
    parent: &Path,
    slug_title: &str,
    kind: NodeKind,
    explicit: Option<PageFormat>,
    settings: &Settings,
    want_order: Option<u32>,
    start: PageStart<'_>,
) -> Result<PathBuf> {
    let parent_info =
        read_node(parent).ok_or_else(|| StoreError::NotFound(format!("{} is not a notebook, section, group or page", parent.display())))?;
    if !parent_info.kind.may_contain().contains(&kind) {
        return Err(StoreError::invalid(format!("a {} cannot contain a {}", parent_info.kind.label().to_lowercase(), kind.label().to_lowercase())));
    }
    let order = want_order.unwrap_or_else(|| next_order(parent));
    let dir = unique_child(parent, &names::slug(slug_title));
    let (now, id) = (iso_now(), new_id());
    fs::create_dir(&dir).map_err(|e| StoreError::io("create", &dir, e))?;
    let written = (|| -> Result<()> {
        if kind == NodeKind::Page {
            let (format, _) = effective_format(Some(parent), explicit, settings);
            let body = match (start, format) {
                (PageStart::Dated(title), PageFormat::Html) => templates::html_page(title, &id, order, &now),
                (PageStart::Dated(title), PageFormat::Cmgfm) => templates::markdown_page(title, &id, order, &now),
                (PageStart::Blank, PageFormat::Html) => html::replace_inner(&templates::html_page(None, &id, order, &now), ""),
                (PageStart::Blank, PageFormat::Cmgfm) => frontmatter::split_front(&templates::markdown_page(None, &id, order, &now)).0,
            };
            let file = dir.join(format.file_name());
            fs::write(&file, body).map_err(|e| StoreError::io("write", &file, e))?;
            let assets = dir.join("assets");
            fs::create_dir(&assets).map_err(|e| StoreError::io("create", &assets, e))?;
        } else {
            let file = dir.join("_node.toml");
            fs::write(&file, node_file(kind, slug_title, &id, Some(order), explicit)).map_err(|e| StoreError::io("write", &file, e))?;
        }
        Ok(())
    })();
    if let Err(e) = written {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(dir)
}

/// Deletes a node and everything inside it. `path` must be inside `root` and be a
/// Nocturne node. Returns the number of nodes removed.
pub fn delete_node(root: &Path, path: &Path) -> Result<usize> {
    let root = fs::canonicalize(root).map_err(|e| StoreError::io("open", root, e))?;
    let path = fs::canonicalize(path).map_err(|e| StoreError::io("open", path, e))?;
    if path == root || !path.starts_with(&root) {
        return Err(StoreError::invalid("only a notebook, section, group or page inside the notebooks folder can be deleted"));
    }
    let node = tree::load_tree(&path).ok_or_else(|| StoreError::invalid(format!("{} is not a Nocturne node", path.display())))?;
    let count = node.count();
    remove_tree(&path).map_err(|e| StoreError::io("delete", &path, e))?;
    Ok(count)
}

/// Deletes a folder and everything in it. `fs::remove_dir_all` fails on a VirtualBox shared
/// folder with OS error 234 ("More data is available"), because the share does not support
/// the directory query it uses; the folder is then emptied entry by entry instead.
pub fn remove_tree(path: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(first) if path.exists() => {
            log::warn!("remove_dir_all failed, deleting entry by entry: path={path:?} error={first}");
            remove_entries(path)
        }
        Err(first) => Err(first),
    }
}

fn remove_entries(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            remove_entries(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    fs::remove_dir(dir)
}

/// Gives a notebook, section group or section a colour, the way OneNote colours a notebook
/// cover or a section tab. `None` removes it, so the node takes the theme's colour again.
/// Pages have no colour: their folder holds the page, not a `_node.toml`.
pub fn set_color(dir: &Path, color: Option<NodeColor>) -> Result<()> {
    if page_file(dir).is_some() {
        return Err(StoreError::invalid("a page has no colour of its own; colour its section instead"));
    }
    let file = dir.join("_node.toml");
    let text = fs::read_to_string(&file).map_err(|_| StoreError::NotFound(format!("{} is not a Nocturne folder", dir.display())))?;
    let out = match color {
        Some(c) => {
            let line = format!("color = {}", kv::quote(c.id()));
            if text.lines().any(|l| l.trim_start().starts_with("color =")) {
                kv::replace_line(&text, "color =", &line)
            } else {
                let mut s = text;
                if !s.ends_with('\n') {
                    s.push('\n');
                }
                s.push_str(&line);
                s.push('\n');
                s
            }
        }
        None => text.lines().filter(|l| !l.trim_start().starts_with("color =")).map(|l| format!("{l}\n")).collect(),
    };
    write_atomic(&file, &out)
}

/// Sets or clears the default page format (`format = "html"` or `format = "cmgfm"`) recorded in a
/// notebook, section group, or section's `_node.toml`. `None` removes the line so new pages below
/// it inherit from an ancestor folder or the global preference. Pages have no `_node.toml`.
pub fn set_node_format(dir: &Path, format: Option<PageFormat>) -> Result<()> {
    if page_file(dir).is_some() {
        return Err(StoreError::invalid("a page already has its own file format; set the format on its notebook or section instead"));
    }
    let file = dir.join("_node.toml");
    let text = fs::read_to_string(&file).map_err(|_| StoreError::NotFound(format!("{} is not a Nocturne folder", dir.display())))?;
    let out = match format {
        Some(f) => {
            let line = format!("format = {}", kv::quote(f.id()));
            if text.lines().any(|l| l.trim_start().starts_with("format =")) {
                kv::replace_line(&text, "format =", &line)
            } else {
                let mut s = text;
                if !s.ends_with('\n') {
                    s.push('\n');
                }
                s.push_str(&line);
                s.push('\n');
                s
            }
        }
        None => text.lines().filter(|l| !l.trim_start().starts_with("format =")).map(|l| format!("{l}\n")).collect(),
    };
    write_atomic(&file, &out)
}

/// Changes the title of a node. The folder name is not changed.
///
/// A new page is written with its title in two places: where the page records it, and as
/// the heading the reader sees. Renaming used to change only the first, so the page said
/// one thing at the top of the window and another on the page - two titles, drifting
/// apart with every rename. The heading moves with the title now, as long as it still
/// says what the title said: a heading someone has edited themselves is theirs, and is
/// left alone.
pub fn set_title(dir: &Path, title: &str) -> Result<()> {
    if let Some((format, file)) = page_file(dir) {
        // A page may have no title: an empty one is written as an empty title key, which is
        // how a page reads as untitled, and its heading is left as it is (issue #132).
        let title = if title.trim().is_empty() { String::new() } else { clean_title(title)? };
        let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
        let was = tree::raw_title(format, &text).unwrap_or_default();
        let renamed = write_page_title(format, &text, &title);
        let out = if title.is_empty() { renamed } else { retitle_heading(&renamed, &was, &title, format) };
        write_atomic(&file, &out)
    } else {
        let title = clean_title(title)?;
        let file = dir.join("_node.toml");
        let text = fs::read_to_string(&file).map_err(|_| StoreError::NotFound(format!("{} is not a Nocturne folder", dir.display())))?;
        write_atomic(&file, &kv::replace_line(&text, "title =", &format!("title = {}", kv::quote(&title))))
    }
}

/// Writes `title` into a page's head: replaces its existing title key, or inserts one if
/// it has none yet, in the same spot a new page would have written it (see
/// `nocturne_formats::templates`). A page with no title of its own needs this path the
/// first time it is given one, which a plain find-and-replace cannot do.
fn write_page_title(format: PageFormat, text: &str, title: &str) -> String {
    match format {
        PageFormat::Html => {
            if html::between(text, "<title>", "</title>").is_some() {
                html::replace_between(text, "<title>", "</title>", &html::escape(title))
            } else {
                match text.find("<meta name=\"nocturne:id\"") {
                    Some(i) => format!("{}<title>{}</title>\n{}", &text[..i], html::escape(title), &text[i..]),
                    None => text.to_string(),
                }
            }
        }
        PageFormat::Cmgfm => {
            let (front, rest) = frontmatter::split_front(text);
            let front = if frontmatter::value(&front, "title").is_some() {
                kv::replace_line(&front, "title:", &format!("title: {}", kv::quote(title)))
            } else {
                let mut out = String::with_capacity(front.len() + title.len() + 16);
                let mut inserted = false;
                for line in front.split_inclusive('\n') {
                    out.push_str(line);
                    if !inserted && line.starts_with("id:") {
                        out.push_str(&format!("title: {}\n", kv::quote(title)));
                        inserted = true;
                    }
                }
                out
            };
            format!("{front}{rest}")
        }
    }
}

/// Rewrites a page's first heading when it still says `was`, leaving it alone otherwise.
///
/// Only the first heading, and only when it matches: a page whose heading has been
/// written by hand is not the title's to change.
fn retitle_heading(body: &str, was: &str, now: &str, format: PageFormat) -> String {
    if was.trim().is_empty() || was.trim() == now.trim() {
        return body.to_string();
    }
    match format {
        PageFormat::Html => {
            let heading = html::between(body, "<h1>", "</h1>");
            match heading {
                Some(h) if html::unescape(&h).trim() == was.trim() => html::replace_between(body, "<h1>", "</h1>", &html::escape(now)),
                _ => body.to_string(),
            }
        }
        PageFormat::Cmgfm => {
            let mut out = String::with_capacity(body.len());
            let mut done = false;
            for line in body.split_inclusive('\n') {
                let bare = line.trim_end_matches(['\n', '\r']);
                if !done && let Some(rest) = bare.strip_prefix("# ") {
                    done = true;
                    if rest.trim() == was.trim() {
                        out.push_str("# ");
                        out.push_str(now);
                        out.push_str(&line[bare.len()..]);
                        continue;
                    }
                }
                out.push_str(line);
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    /// A page says its title twice: once where the page records it, once as the heading a
    /// reader sees. Renaming has to move both, or the window shows one and the page the
    /// other - which is what the owner saw.
    #[test]
    fn renaming_a_page_moves_its_heading_too() {
        for format in [PageFormat::Html, PageFormat::Cmgfm] {
            let t = TempDir::new(&format!("retitle-{}", format.id()));
            let s = settings(&t);
            let nb = create_notebook(&root(&t), "Book", Some(format), &s).expect("notebook");
            let page = create_node(&nb, "First name", nocturne_model::NodeKind::Page, Some(format), &s).expect("page");

            // A page written before the title moved out of the body carries it as a
            // heading too. Renaming moves both, or the window and the page disagree.
            let file = page_file(&page).expect("file").1;
            let had = fs::read_to_string(&file).expect("read");
            let old_style = match format {
                PageFormat::Html => had.replace("<body>", "<body>\n<h1>First name</h1>"),
                PageFormat::Cmgfm => had.replace("---\n\n", "---\n\n# First name\n\n"),
            };
            fs::write(&file, &old_style).expect("write");

            set_title(&page, "Second name").expect("rename");
            let text = fs::read_to_string(&file).expect("read");
            assert!(text.contains("Second name"), "{format:?}: the new name is there:\n{text}");
            assert!(!text.contains("First name"), "{format:?}: and the old one is gone everywhere:\n{text}");

            // A heading someone has written themselves is theirs: renaming leaves it. A new
            // page has none - its title is in the head alone - so the test writes one.
            let file = page_file(&page).expect("file").1;
            let text = fs::read_to_string(&file).expect("read");
            let mine = match format {
                PageFormat::Html => text.replace("<body>", "<body>\n<h1>My own heading</h1>"),
                PageFormat::Cmgfm => text.replace("---\n\n", "---\n\n# My own heading\n\n"),
            };
            fs::write(&file, &mine).expect("write");
            set_title(&page, "Third name").expect("rename again");
            let text = fs::read_to_string(&file).expect("read");
            assert!(text.contains("My own heading"), "{format:?}: a heading of their own is left alone:\n{text}");
            assert!(text.contains("Third name"), "{format:?}: while the title still changes:\n{text}");
        }
    }

    fn settings(t: &TempDir) -> Settings {
        Settings::at(t.path().join("settings").join("s.toml"))
    }

    fn root(t: &TempDir) -> PathBuf {
        t.path().join("notebooks")
    }

    #[test]
    fn notebook_records_its_own_format() {
        let t = TempDir::new("ops1");
        let s = settings(&t);
        s.set_default_format(PageFormat::Cmgfm).expect("set");
        let nb = create_notebook(&root(&t), "Work", None, &s).expect("nb");
        assert_eq!(read_node(&nb).and_then(|i| i.format), Some(PageFormat::Cmgfm));
        // Changing the global setting later does not change this notebook.
        s.set_default_format(PageFormat::Html).expect("set");
        let page = create_node(&nb, "P", NodeKind::Page, None, &s).expect("page");
        assert!(page.join("index.md").is_file(), "the notebook's own setting wins over the global one");
    }

    #[test]
    fn format_cascade_in_order() {
        let t = TempDir::new("ops2");
        let s = settings(&t);
        let r = root(&t);
        let nb = create_notebook(&r, "NB", None, &s).expect("nb");
        assert_eq!(effective_format(Some(&nb), None, &s), (PageFormat::Html, FormatSource::Tree));
        let sec = create_node(&nb, "Ideas", NodeKind::Section, Some(PageFormat::Cmgfm), &s).expect("sec");
        assert_eq!(effective_format(Some(&sec), None, &s), (PageFormat::Cmgfm, FormatSource::Tree));
        assert_eq!(effective_format(Some(&sec), Some(PageFormat::Html), &s), (PageFormat::Html, FormatSource::Explicit));
        let plain = t.path().join("plain");
        fs::create_dir_all(&plain).expect("dir");
        assert_eq!(effective_format(Some(&plain), None, &s), (PageFormat::Html, FormatSource::BuiltIn));
        s.set_default_format(PageFormat::Cmgfm).expect("set");
        assert_eq!(effective_format(Some(&plain), None, &s), (PageFormat::Cmgfm, FormatSource::Global));
    }

    #[test]
    fn kinds_follow_the_containment_rules() {
        let t = TempDir::new("ops3");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        let sec = create_node(&nb, "S", NodeKind::Section, None, &s).expect("sec");
        assert!(create_node(&sec, "Bad", NodeKind::Section, None, &s).is_err(), "a section cannot hold a section");
        assert!(create_node(&sec, "Bad", NodeKind::Notebook, None, &s).is_err());
        let g = create_node(&nb, "G", NodeKind::SectionGroup, None, &s).expect("group");
        assert!(create_node(&g, "Inner", NodeKind::SectionGroup, None, &s).is_ok(), "groups nest");
        let page = create_node(&sec, "P", NodeKind::Page, None, &s).expect("page");
        assert!(create_node(&page, "Sub", NodeKind::Page, None, &s).is_ok(), "pages nest");
        let plain = t.path().join("plain");
        fs::create_dir_all(&plain).expect("dir");
        assert!(create_node(&plain, "X", NodeKind::Page, None, &s).is_err(), "not inside a notebook");
    }

    /// Issue #167: Move puts a page, with its subpages and files, into another section, last
    /// there; Copy leaves the original and gives every copied node an id of its own.
    #[test]
    fn a_page_moves_and_copies_into_another_section_with_everything_in_it() {
        let t = TempDir::new("ops-move-copy");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        let a = create_node(&nb, "Section A", NodeKind::Section, None, &s).expect("a");
        let b = create_node(&nb, "Section B", NodeKind::Section, None, &s).expect("b");
        let page = create_node(&a, "Plan", NodeKind::Page, None, &s).expect("page");
        let sub = create_node(&page, "Detail", NodeKind::Page, None, &s).expect("subpage");
        fs::write(page.join("assets").join("note.txt"), "kept").expect("a file");
        fs::write(page.join("ink.svg"), "<svg/>").expect("ink");
        let there = create_node(&b, "Already", NodeKind::Page, None, &s).expect("a page already there");
        let id_of = |p: &Path| read_node(p).map(|n| n.id).expect("an id");
        let (page_id, sub_id) = (id_of(&page), id_of(&sub));

        // Copy: the original stays, the copy has everything and new ids, and goes last.
        let copy = copy_node(&page, &b).expect("copy");
        assert!(page.is_dir(), "the original is still there");
        assert_eq!(fs::read_to_string(copy.join("assets").join("note.txt")).expect("the file came along"), "kept");
        assert!(copy.join("ink.svg").is_file(), "and the ink");
        let copied_sub = node_children(&copy).into_iter().next().expect("the subpage came along");
        assert_ne!(id_of(&copy), page_id, "the copy has an id of its own");
        assert_ne!(id_of(&copied_sub), sub_id, "and so does its subpage");
        let order = |p: &Path| read_node(p).map(|n| n.order).expect("order");
        assert!(order(&copy) > order(&there), "the copy goes last");

        // Move: into B again, where its folder name is taken now, so it gets the next free one.
        let moved = move_node(&page, &b).expect("move");
        assert!(!page.exists(), "it left section A");
        assert_ne!(moved, copy, "the copy is not overwritten");
        assert_eq!(id_of(&moved), page_id, "a moved page is the same page");
        assert!(moved.join("assets").join("note.txt").is_file(), "with its files");
        assert_eq!(node_children(&moved).len(), 1, "and its subpage");
        assert!(order(&moved) > order(&copy), "last again");
    }

    #[test]
    fn a_failed_move_to_a_new_section_leaves_the_source_in_place() {
        let t = TempDir::new("ops-move-new-section-rollback");
        let s = settings(&t);
        let source = create_notebook(&root(&t), "Source", None, &s).expect("source notebook");
        let dest = create_notebook(&root(&t), "Destination", None, &s).expect("destination notebook");
        let section = create_node(&source, "Notes", NodeKind::Section, None, &s).expect("source section");
        let page = create_node(&section, "Plan", NodeKind::Page, None, &s).expect("page");
        let metadata = page.join(".nocturne");
        fs::create_dir(&metadata).expect("page metadata folder");
        fs::write(metadata.join("versions"), "a file blocking the version folder").expect("unusable version path");

        assert!(transfer_page_to_new_section(&page, &dest, "New Section 1", &s, move_node).is_err());
        assert!(crate::page::load_page(&page).is_ok(), "the page can still be opened from its source section");
        assert!(child_dirs(&dest).is_empty(), "the failed move leaves no empty section behind");
    }

    #[test]
    fn restoring_a_copied_pages_history_keeps_the_copys_id() {
        for format in PageFormat::ALL {
            let t = TempDir::new("ops-copy-history");
            let settings = settings(&t);
            let notebook = create_notebook(&root(&t), "Notebook", Some(format), &settings).expect("notebook");
            let page = create_node(&notebook, "Page", NodeKind::Page, None, &settings).expect("page");
            crate::page::save_body(&page, "a later version").expect("save original");
            let copy = copy_node(&page, &notebook).expect("copy");
            let copy_id = read_node(&copy).expect("copy node").id;
            let versions = crate::page::versions(&copy).expect("versions");
            let version = versions.first().expect("copied history");

            crate::page::restore_version(&copy, &version.id).expect("restore copied history");

            assert_eq!(read_node(&copy).expect("restored copy").id, copy_id);
            assert_ne!(read_node(&page).expect("original").id, copy_id);
            assert!(!crate::page::load_page(&copy).expect("restored page").body.contains("a later version"));
        }
    }

    #[test]
    fn the_cross_volume_move_fallback_preserves_an_existing_destination() {
        let t = TempDir::new("ops-move-existing-target");
        let from = t.path().join("source");
        let to = t.path().join("target");
        fs::create_dir(&from).expect("source folder");
        fs::create_dir(&to).expect("existing destination folder");
        fs::write(from.join("source.txt"), "source").expect("source file");
        fs::write(to.join("target.txt"), "target").expect("destination file");

        assert!(copy_and_remove_tree(&from, &to, 10).is_err());
        assert_eq!(fs::read_to_string(from.join("source.txt")).expect("source file remains"), "source");
        assert_eq!(fs::read_to_string(to.join("target.txt")).expect("destination file remains"), "target");
    }

    #[cfg(unix)]
    #[test]
    fn the_cross_volume_move_fallback_keeps_the_source_if_it_cannot_copy_an_entry() {
        let t = TempDir::new("ops-move-incomplete-copy");
        let s = settings(&t);
        let notebook = create_notebook(&root(&t), "Notebook", None, &s).expect("notebook");
        let source = create_node(&notebook, "Page", NodeKind::Page, None, &s).expect("page");
        let note = source.join("note.txt");
        let link = source.join("shortcut.txt");
        let to = t.path().join("target");
        fs::write(&note, "kept").expect("note");
        std::os::unix::fs::symlink(&note, &link).expect("link");

        assert!(relocate_node(&source, &to, 10).is_err());
        assert!(copy_and_remove_tree(&source, &to, 10).is_err());
        assert!(!to.exists());
        assert_eq!(fs::read_link(link).expect("source link remains"), note);
        assert_eq!(fs::read_to_string(note).expect("source file remains"), "kept");
    }

    #[test]
    fn move_and_copy_refuse_a_place_that_cannot_hold_the_node() {
        let t = TempDir::new("ops-move-refuse");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        let other = create_notebook(&root(&t), "Other", None, &s).expect("other");
        let section = create_node(&nb, "Section", NodeKind::Section, None, &s).expect("section");
        let page = create_node(&section, "Page", NodeKind::Page, None, &s).expect("page");
        let sub = create_node(&page, "Sub", NodeKind::Page, None, &s).expect("sub");
        assert!(move_node(&section, &page).is_err(), "a section cannot go into a page");
        assert!(move_node(&page, &sub).is_err(), "a page cannot go inside itself");
        assert!(copy_node(&page, &page).is_err(), "nor be copied into itself");
        assert!(move_node(&nb, &other).is_err(), "a notebook is not moved into another");
        // A section into another notebook is fine, and keeps its pages.
        let moved = move_node(&section, &other).expect("a section into another notebook");
        assert!(moved.starts_with(fs::canonicalize(&other).expect("other")));
        assert_eq!(node_children(&moved).len(), 1);
    }

    #[test]
    fn pages_nest_far_beyond_three_levels() {
        let t = TempDir::new("ops4");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        let mut p = create_node(&nb, "Top", NodeKind::Page, None, &s).expect("top");
        for i in 1..=20 {
            p = create_node(&p, &format!("Level {i}"), NodeKind::Page, None, &s).expect("sub");
        }
        assert!(read_node(&p).is_some());
    }

    #[test]
    fn same_titles_get_distinct_folders_ignoring_case() {
        let t = TempDir::new("ops5");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        let a = create_node(&nb, "Notes", NodeKind::Page, None, &s).expect("a");
        let b = create_node(&nb, "NOTES", NodeKind::Page, None, &s).expect("b");
        let c = create_node(&nb, "notes", NodeKind::Page, None, &s).expect("c");
        let names: HashSet<String> = [a, b, c].iter().map(|p| tree::folder_name(p).to_lowercase()).collect();
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn reserved_names_are_avoided() {
        let t = TempDir::new("ops6");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        let p = create_node(&nb, "CON", NodeKind::Page, None, &s).expect("page");
        assert_eq!(tree::folder_name(&p), "con-page");
    }

    #[test]
    fn colours_are_saved_removed_and_survive_a_rename() {
        let t = TempDir::new("ops-color");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        let section = create_node(&nb, "Work", NodeKind::Section, None, &s).expect("section");
        assert_eq!(read_node(&section).and_then(|i| i.color), None, "a new section has no colour");
        set_color(&section, Some(NodeColor::Teal)).expect("set");
        assert_eq!(read_node(&section).and_then(|i| i.color), Some(NodeColor::Teal));
        // Setting it again replaces the line instead of adding a second one.
        set_color(&section, Some(NodeColor::Red)).expect("set again");
        let text = fs::read_to_string(section.join("_node.toml")).expect("read");
        assert_eq!(text.lines().filter(|l| l.starts_with("color =")).count(), 1);
        assert_eq!(read_node(&section).and_then(|i| i.color), Some(NodeColor::Red));
        // The rest of the file is untouched.
        set_title(&section, "Work v2").expect("rename");
        assert_eq!(read_node(&section).and_then(|i| i.color), Some(NodeColor::Red));
        assert_eq!(read_node(&section).map(|i| i.title), Some("Work v2".to_string()));
        set_color(&section, None).expect("clear");
        assert_eq!(read_node(&section).and_then(|i| i.color), None);
        assert!(read_node(&section).is_some(), "clearing the colour keeps the node");
        // A notebook can be coloured; a page cannot.
        set_color(&nb, Some(NodeColor::Blue)).expect("notebook");
        assert_eq!(read_node(&nb).and_then(|i| i.color), Some(NodeColor::Blue));
        let page = create_node(&section, "Note", NodeKind::Page, None, &s).expect("page");
        assert!(set_color(&page, Some(NodeColor::Blue)).is_err());
        assert!(set_color(&t.path().join("nowhere"), Some(NodeColor::Blue)).is_err());
    }

    #[test]
    fn titles_are_validated() {
        let t = TempDir::new("ops7");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        assert!(create_node(&nb, "   ", NodeKind::Page, None, &s).is_err());
        assert!(create_node(&nb, &"x".repeat(MAX_TITLE + 1), NodeKind::Page, None, &s).is_err());
        assert!(create_node(&nb, "a\u{0}b", NodeKind::Page, None, &s).is_err());
        assert!(create_notebook(&root(&t), "", None, &s).is_err());
    }

    #[test]
    fn unusual_titles_still_make_valid_folders() {
        let t = TempDir::new("ops8");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        for title in
            ["a/b\\c:d*e?f\"g<h>i|j", "  spaced  ", "tab\tchars", "emoji \u{1F600}", "???", "\u{e9}\u{e8} accents", "CON.txt", "trailing dot."]
        {
            let title = title.replace('\t', " ");
            let p = create_node(&nb, &title, NodeKind::Page, None, &s).expect("page");
            assert!(names::validate_component(&tree::folder_name(&p)).is_ok(), "{title:?} gave {:?}", tree::folder_name(&p));
        }
    }

    #[test]
    fn rename_title_for_pages_and_containers() {
        let t = TempDir::new("ops9");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        let html_page = create_node(&nb, "One", NodeKind::Page, Some(PageFormat::Html), &s).expect("html");
        let md_page = create_node(&nb, "Two", NodeKind::Page, Some(PageFormat::Cmgfm), &s).expect("md");
        set_title(&html_page, "A & B").expect("title");
        set_title(&md_page, "Say \"hi\"").expect("title");
        set_title(&nb, "Renamed").expect("title");
        assert_eq!(read_node(&html_page).map(|i| i.title).as_deref(), Some("A & B"));
        assert_eq!(read_node(&md_page).map(|i| i.title).as_deref(), Some("Say \"hi\""));
        assert_eq!(read_node(&nb).map(|i| i.title).as_deref(), Some("Renamed"));
        assert!(set_title(&nb, "  ").is_err(), "a notebook or section needs a title");
    }

    /// Issue #132: a page's title can be cleared, in both formats. The page is then untitled,
    /// as a new page is, and stays so when it is opened again; its heading is left alone.
    #[test]
    fn a_page_title_can_be_cleared() {
        let t = TempDir::new("ops-clear-title");
        let s = settings(&t);
        let nb = create_notebook(&root(&t), "NB", None, &s).expect("nb");
        for format in [PageFormat::Html, PageFormat::Cmgfm] {
            let page = create_node(&nb, "Named Page", NodeKind::Page, Some(format), &s).expect("page");
            crate::page::save_body(&page, if format == PageFormat::Html { "<p>words</p>" } else { "words\n" }).expect("body");
            set_title(&page, "  ").expect("cleared");
            let loaded = crate::page::load_page(&page).expect("load");
            assert!(!loaded.has_title, "{format:?}: the page is untitled");
            assert_eq!(read_node(&page).map(|i| i.title).as_deref(), Some(crate::tree::UNTITLED_PAGE), "{format:?}");
            assert!(loaded.body.contains("words"), "{format:?}: the body is as it was");
            set_title(&page, "Named again").expect("titled again");
            assert_eq!(read_node(&page).map(|i| i.title).as_deref(), Some("Named again"), "{format:?}");
        }
    }

    #[test]
    fn delete_is_confined_and_counts() {
        let t = TempDir::new("ops10");
        let s = settings(&t);
        let r = root(&t);
        let nb = create_notebook(&r, "NB", None, &s).expect("nb");
        let p = create_node(&nb, "P", NodeKind::Page, None, &s).expect("p");
        create_node(&p, "Sub", NodeKind::Page, None, &s).expect("sub");
        assert!(delete_node(&r, &r).is_err(), "never the root");
        assert!(delete_node(&r, t.path()).is_err(), "never outside the root");
        assert!(delete_node(&r, &p.join("assets")).is_err(), "assets is not a node");
        assert_eq!(delete_node(&r, &p).expect("delete"), 2);
        assert!(!p.exists());
        assert!(nb.exists());
    }

    /// The fallback `remove_tree` takes on a VirtualBox share, where `remove_dir_all` fails
    /// with OS error 234: a whole notebook, nested folders and files, goes entry by entry.
    #[test]
    fn a_notebook_is_deleted_entry_by_entry() {
        let t = TempDir::new("ops-remove-entries");
        let s = settings(&t);
        let r = root(&t);
        let nb = create_notebook(&r, "NB", None, &s).expect("nb");
        let sec = create_node(&nb, "Section", NodeKind::Section, None, &s).expect("section");
        let p = create_node(&sec, "Page", NodeKind::Page, None, &s).expect("page");
        fs::create_dir_all(p.join("assets")).expect("assets");
        fs::write(p.join("assets").join("a.docx"), b"x").expect("attachment");

        remove_entries(&nb).expect("delete entry by entry");
        assert!(!nb.exists(), "the notebook folder is gone");
        assert!(r.exists(), "the notebooks folder is kept");
    }

    /// The same delete through a verbatim network share path (`\\?\UNC\...`), the form a
    /// notebook on a shared folder has in the app.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_notebook_on_a_network_share_is_deleted() {
        let t = TempDir::new("ops-remove-unc");
        let s = settings(&t);
        let r = root(&t);
        let nb = create_notebook(&r, "NB", None, &s).expect("nb");
        create_node(&nb, "Section", NodeKind::Section, None, &s).expect("section");
        let local = tree::display_path(&fs::canonicalize(&nb).expect("canonical"));
        let (drive, rest) = local.split_once(":\\").expect("a drive path");
        let shared = PathBuf::from(format!(r"\\?\UNC\localhost\{drive}$\{rest}"));
        assert!(shared.is_dir(), "the admin share reaches the notebook: {shared:?}");

        remove_tree(&shared).expect("delete through the share");
        assert!(!nb.exists());
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn move_verification_detects_changed_removed_and_added_files() {
        let t = TempDir::new("ops-move-verify");
        let source = t.path().join("source");
        let copy = t.path().join("copy");
        fs::create_dir_all(source.join("assets")).expect("assets");
        let file = source.join("assets/note");
        fs::write(&file, [1u8; 10000]).expect("first version");
        copy_tree(&source, &copy).expect("copy");
        verify_move_copy(&source, &copy).expect("same content");
        fs::write(&file, [2u8; 10000]).expect("same size replacement");
        assert!(verify_move_copy(&source, &copy).is_err());
        fs::remove_file(&file).expect("remove original");
        assert!(verify_move_copy(&source, &copy).is_err());
        fs::write(&file, [1u8; 10000]).expect("restore");
        fs::write(source.join("new"), "draft").expect("late change");
        assert!(verify_move_copy(&source, &copy).is_err());
    }

    #[test]
    fn cross_device_move_staging_publishes_one_complete_page_and_preserves_a_collision() {
        let t = TempDir::new("ops-move-across-volumes");
        let settings = settings(&t);
        let notebook = create_notebook(&root(&t), "Notebook", None, &settings).expect("notebook");
        let source = create_node(&notebook, "Source", NodeKind::Section, None, &settings).expect("source");
        let target = create_node(&notebook, "Target", NodeKind::Section, None, &settings).expect("target");
        let page = create_node(&source, "Journal", NodeKind::Page, None, &settings).expect("page");
        let detail = create_node(&page, "Detail", NodeKind::Page, None, &settings).expect("subpage");
        let detail_id = read_node(&detail).map(|node| node.id);
        let existing = create_node(&target, "Journal", NodeKind::Page, None, &settings).expect("unrelated page");
        let original_target = read_node(&existing);
        assert!(copy_and_remove_tree(&page, &existing, 30).is_err());
        assert_eq!(read_node(&existing), original_target);
        assert!(detail.is_dir());
        let restored = target.join("journal-2");
        copy_and_remove_tree(&page, &restored, 20).expect("transfer complete subtree");
        assert!(!page.exists());
        assert_eq!(read_node(&restored.join("detail")).map(|node| node.id), detail_id);
        assert_eq!(read_node(&restored).map(|node| node.order), Some(20));
        assert_eq!(fs::read_dir(source).expect("clean source").count(), 1);
        assert_eq!(fs::read_dir(target).expect("clean destination").count(), 3);
    }

    #[test]
    fn set_node_format_updates_and_clears_notebook_and_section_format() {
        let t = TempDir::new("ops-node-format");
        let s = settings(&t);
        let r = root(&t);
        let nb = create_notebook(&r, "Research", Some(PageFormat::Html), &s).expect("nb");
        let sec = create_node(&nb, "Notes", NodeKind::Section, None, &s).expect("section");
        let existing_page = create_node(&sec, "Old HTML", NodeKind::Page, None, &s).expect("html page");
        assert_eq!(tree::read_node(&existing_page).and_then(|n| n.format), Some(PageFormat::Html));

        // Switch notebook _node.toml to cmgfm: new pages become index.md while existing pages stay untouched.
        set_node_format(&nb, Some(PageFormat::Cmgfm)).expect("switch to cmgfm");
        assert_eq!(tree::read_node(&nb).and_then(|n| n.format), Some(PageFormat::Cmgfm));
        let md_page = create_node(&sec, "New Markdown", NodeKind::Page, None, &s).expect("md page");
        assert_eq!(tree::read_node(&md_page).and_then(|n| n.format), Some(PageFormat::Cmgfm));
        assert!(md_page.join("index.md").is_file());
        assert!(existing_page.join("index.html").is_file());

        // Clearing format falls back to global setting, and pages themselves reject set_node_format.
        set_node_format(&nb, None).expect("clear format");
        assert_eq!(tree::read_node(&nb).and_then(|n| n.format), None);
        assert!(set_node_format(&md_page, Some(PageFormat::Html)).is_err());
    }

    #[test]
    fn creating_a_node_after_deleting_an_earlier_sibling_does_not_collide_orders() {
        let t = TempDir::new("ops-order-after-delete");
        let s = settings(&t);
        let r = root(&t);
        let nb = create_notebook(&r, "NB", None, &s).expect("nb");
        let first = create_node(&nb, "First", NodeKind::Page, None, &s).expect("first");
        let _second = create_node(&nb, "Second", NodeKind::Page, None, &s).expect("second");
        let last = create_node(&nb, "ZZ Last", NodeKind::Page, None, &s).expect("last");
        assert_eq!(read_node(&last).map(|n| n.order), Some(30));

        delete_node(&r, &first).expect("delete first");
        let added = create_node(&nb, "AA Added", NodeKind::Page, None, &s).expect("added");
        assert_eq!(read_node(&added).map(|n| n.order), Some(40));
        assert_eq!(child_dirs(&nb).last(), Some(&added), "newly added page stays last instead of colliding at order 30");
    }

    #[test]
    fn failed_copy_during_move_cleans_up_partial_target() {
        let t = TempDir::new("ops-move-partial-cleanup");
        let src = t.path().join("src");
        fs::create_dir_all(&src).expect("src");
        fs::write(src.join("a-copied-first.txt"), b"hello").expect("file a");

        // Error when destination parent does not exist leaves source intact.
        let bad_dst = t.path().join("missing-parent").join("dst");
        assert!(copy_and_remove_tree(&src, &bad_dst, 10).is_err());
        assert!(!bad_dst.exists());
        assert!(src.join("a-copied-first.txt").is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dst = t.path().join("dst");
            let blocked = src.join("z-unreadable.txt");
            fs::write(&blocked, b"secret").expect("file z");
            fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).expect("chmod 000");
            let unreadable = fs::read(&blocked).is_err();
            if unreadable {
                let res = copy_and_remove_tree(&src, &dst, 10);
                fs::set_permissions(&blocked, fs::Permissions::from_mode(0o644)).expect("restore perms");
                assert!(res.is_err(), "copying an unreadable file must fail");
                assert!(!dst.exists(), "partial destination tree must be removed on copy failure");
                assert!(src.join("a-copied-first.txt").is_file(), "source tree must remain untouched");
            } else {
                fs::set_permissions(&blocked, fs::Permissions::from_mode(0o644)).expect("restore perms");
            }
        }
    }
}
