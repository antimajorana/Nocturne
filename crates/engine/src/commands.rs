//! The command registry. One `CommandSpec` per user-visible action.

use crate::error::EngineError;
use crate::session::Session;
use crate::tool_state::EraserToggleMode;
use crate::{conflicts, recovery};
use nocturne_model::{Dir, NodeColor, NodeKind, PageFormat};
use nocturne_store::check::Report;
use nocturne_store::page::Page;
use nocturne_store::page::Version;
use nocturne_store::recycle::Recycled;
use nocturne_store::search::Hit;
use nocturne_store::tags::Tagged;
use nocturne_store::{StoreError, assets, check, notebook_trash, ops, page, page_templates, recycle, tags, tree};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[path = "page_links.rs"]
mod page_links;

pub type Params = BTreeMap<String, String>;

#[derive(Debug)]
pub enum Output {
    None,
    Path(PathBuf),
    Text(String),
    Page(Page),
    Versions(Vec<Version>),
    Recycled(Vec<Recycled>),
    Hits(Vec<Hit>),
    Tagged(Vec<Tagged>),
    Report(Report),
    Count(usize),
    Json(serde_json::Value),
}

pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Parameters, one per line: `name (required|optional): meaning`.
    pub params: &'static str,
    /// True if the command can change the notebook tree (the session reloads it afterwards).
    pub changes_tree: bool,
    pub run: fn(&mut Session, &Params) -> Result<Output, EngineError>,
}

pub(crate) fn req<'a>(p: &'a Params, key: &'static str) -> Result<&'a str, EngineError> {
    p.get(key).map(String::as_str).ok_or(EngineError::MissingParam(key))
}

fn opt_format(p: &Params) -> Result<Option<PageFormat>, EngineError> {
    match p.get("format").map(|f| f.trim()).filter(|f| !f.is_empty()) {
        Some(f) => Ok(Some(PageFormat::parse(f)?)),
        None => Ok(None),
    }
}

/// What a new notebook starts with, the way OneNote does it: one section and one empty page.
/// Microsoft's accessibility documentation describes a new notebook as getting a section named
/// "New Section 1" and one empty, unnamed page. The page itself carries no title: this is
/// only the word shown in its place, the same one `tree::UNTITLED_PAGE` falls back to
/// everywhere else a page with nothing typed in it is displayed.
pub const FIRST_SECTION: &str = "New Section 1";

fn notebook_create(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let dir = ops::create_notebook(s.root(), req(p, "name")?, opt_format(p)?, &s.settings)?;
    if p.get("empty").map(String::as_str) != Some("true") {
        let section = ops::create_node(&dir, FIRST_SECTION, NodeKind::Section, None, &s.settings)?;
        ops::create_untitled_page(&section, None, None, &s.settings)?;
    }
    Ok(Output::Path(dir))
}

fn node_create(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let parent = s.resolve(req(p, "parent")?)?;
    let kind = NodeKind::parse(req(p, "kind")?).ok_or_else(|| EngineError::BadParam("kind must be section-group, section or page".into()))?;
    let order = match p.get("order").map(|o| o.trim()).filter(|o| !o.is_empty()) {
        Some(o) => Some(o.parse::<u32>().map_err(|_| EngineError::BadParam("order must be a whole number".into()))?),
        None => None,
    };
    let title = p.get("title").map(|t| t.trim()).filter(|t| !t.is_empty());
    // A section group or section always needs a real title. A page does not: leaving
    // `title` out (or blank) creates it untitled, the "Add Page" case.
    let blank = parse_opt_bool(p, "blank")?.unwrap_or_default();
    if blank && (kind != NodeKind::Page || title.is_some()) {
        return Err(EngineError::BadParam("blank requires an untitled page".into()));
    }
    let dir = match title {
        None if blank => ops::create_blank_page(&parent, opt_format(p)?, order, &s.settings)?,
        Some(title) => ops::create_node_at(&parent, title, kind, opt_format(p)?, &s.settings, order)?,
        None if kind == NodeKind::Page => ops::create_untitled_page(&parent, opt_format(p)?, order, &s.settings)?,
        None => return Err(EngineError::MissingParam("title")),
    };
    Ok(Output::Path(dir))
}

fn node_demote(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let moved = ops::make_subpage(&path)?;
    s.relocate_favourite_paths(&path, &moved);
    Ok(Output::Path(moved))
}

fn node_promote(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let moved = ops::promote_subpage(&path)?;
    s.relocate_favourite_paths(&path, &moved);
    Ok(Output::Path(moved))
}

fn node_move(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let moved = transfer_node(s, p, &path, ops::move_node)?;
    s.relocate_favourite_paths(&path, &moved);
    Ok(Output::Path(moved))
}

fn node_copy(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    Ok(Output::Path(transfer_node(s, p, &path, ops::copy_node)?))
}

fn transfer_node(
    s: &Session,
    p: &Params,
    path: &Path,
    transfer: fn(&Path, &Path) -> nocturne_store::Result<PathBuf>,
) -> Result<PathBuf, EngineError> {
    let dest = s.resolve(req(p, "to")?)?;
    let new_path = if let Some(title) = p.get("new_section").map(|name| name.trim()).filter(|name| !name.is_empty()) {
        ops::transfer_page_to_new_section(path, &dest, title, &s.settings, transfer)?
    } else {
        transfer(path, &dest)?
    };
    Ok(new_path)
}

fn page_templates_list(s: &mut Session, _p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Text(page_templates::describe(&page_templates::list(s.root()))))
}

fn page_from_template(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let parent = s.resolve(req(p, "parent")?)?;
    let id = req(p, "template")?;
    let template =
        page_templates::find(s.root(), id).ok_or_else(|| EngineError::BadParam(format!("there is no template {id}; page.templates lists them")))?;
    Ok(Output::Path(page_templates::new_page(&template, &parent, &s.settings)?))
}

fn page_save_template(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let page = s.resolve(req(p, "path")?)?;
    Ok(Output::Path(page_templates::save(s.root(), &page, req(p, "name")?)?))
}

fn page_remove_template(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let id = req(p, "template")?;
    page_templates::remove(s.root(), id)?;
    Ok(Output::Text(format!("removed {id}")))
}

fn node_move_up(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Path(ops::move_page(&s.resolve(req(p, "path")?)?, true)?))
}

fn node_renumber(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let section = s.resolve(req(p, "path")?)?;
    ops::renumber_children(&section)?;
    Ok(Output::Path(section))
}

fn node_move_down(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Path(ops::move_page(&s.resolve(req(p, "path")?)?, false)?))
}

fn node_color(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let raw = req(p, "color")?.trim();
    let color = if raw.is_empty() || raw == "none" || raw == "default" {
        None
    } else {
        Some(
            NodeColor::parse(raw)
                .ok_or_else(|| EngineError::BadParam(format!("color must be none or one of: {}", NodeColor::ALL.map(|c| c.id()).join(", "))))?,
        )
    };
    ops::set_color(&path, color)?;
    Ok(Output::None)
}

fn node_delete(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let mut ancestor = path.as_path();
    let notebook = loop {
        if tree::read_node(ancestor).is_some_and(|node| node.kind == NodeKind::Notebook) {
            break ancestor.to_path_buf();
        }
        ancestor = ancestor.parent().ok_or_else(|| EngineError::BadParam("that node is not inside a notebook".into()))?;
    };
    let (count, receipt) = recycle::delete_with_receipt(&notebook, &path)?;
    Ok(if p.get("receipt").is_some_and(|value| value == "true") { Output::Text(receipt) } else { Output::Count(count) })
}

fn trash_notebook(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.root().join(req(p, "path")?);
    Ok(Output::Text(notebook_trash::trash(s.root(), &path)?))
}

fn trash_list(s: &mut Session, _: &Params) -> Result<Output, EngineError> {
    Ok(Output::Recycled(notebook_trash::list(s.root())?))
}

fn trash_restore(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Path(notebook_trash::restore(s.root(), req(p, "id")?)?))
}

fn trash_purge(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    crate::sync::purge_local_copy(s.root(), &s.settings, None, req(p, "id")?)?;
    Ok(Output::None)
}

fn recycle_list(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let notebook = s.resolve(req(p, "notebook")?)?;
    Ok(Output::Recycled(recycle::list(&notebook)?))
}

fn recycle_restore(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let notebook = s.resolve(req(p, "notebook")?)?;
    recycle::restore(&notebook, req(p, "id")?)?;
    Ok(Output::None)
}

fn recycle_purge(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let notebook = s.resolve(req(p, "notebook")?)?;
    crate::sync::purge_local_copy(s.root(), &s.settings, Some(&notebook), req(p, "id")?)?;
    Ok(Output::None)
}

fn node_title(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    ops::set_title(&path, req(p, "title")?)?;
    Ok(Output::None)
}

fn page_load(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Page(page::load_page(&s.resolve(req(p, "path")?)?)?))
}

fn page_favourite(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let read = |requested: &str| {
        let path = s.resolve(requested)?;
        let info = tree::read_node(&path)
            .filter(|node| node.kind == NodeKind::Page)
            .ok_or_else(|| EngineError::BadParam("favourites can only contain pages".into()))?;
        Ok::<_, EngineError>((path, info.id))
    };
    let (pages, enabled) = if let Some(raw) = p.get("paths") {
        if p.contains_key("path") {
            return Err(EngineError::BadParam("choose path or paths".into()));
        }
        let paths: Vec<String> = serde_json::from_str(raw).map_err(|_| EngineError::BadParam("paths must be a JSON string array".into()))?;
        if paths.is_empty() {
            return Err(EngineError::BadParam("select at least one page".into()));
        }
        let enabled = parse_opt_bool(p, "enabled")?.ok_or(EngineError::MissingParam("enabled"))?;
        let pages = paths.iter().map(|path| read(path)).collect::<Result<Vec<_>, _>>()?;
        let expected = s.open_page_ids();
        if pages.iter().any(|(path, id)| expected.get(path.as_path()).copied() != Some(id.as_str())) {
            return Err(EngineError::BadParam("the page selection has changed".into()));
        }
        (pages, enabled)
    } else {
        let (path, id) = read(req(p, "path")?)?;
        let enabled = switch_param(p, "enabled", s.is_page_favourite(&path, &id))?;
        (vec![(path, id)], enabled)
    };
    s.set_page_favourites(pages, enabled)?;
    Ok(Output::Json(serde_json::json!({ "favourite": enabled })))
}

fn page_save(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    Ok(Output::Text(page::save_body(&path, req(p, "body")?)?))
}

fn page_versions(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Versions(page::versions(&s.resolve(req(p, "path")?)?)?))
}

fn page_version_restore(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    page::restore_version(&path, req(p, "id")?)?;
    Ok(Output::None)
}

fn page_detach(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let name = req(p, "name")?;
    assets::remove(&path, name)?;
    Ok(Output::Text(format!("removed assets/{name}")))
}

fn page_attach(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    Ok(Output::Text(assets::attach_file(&path, std::path::Path::new(req(p, "source")?))?))
}

fn default_format_get(s: &mut Session, _p: &Params) -> Result<Output, EngineError> {
    let (f, source) = s.settings.global_format();
    Ok(Output::Text(format!("{} ({})", f.id(), source.label())))
}

fn default_format_set(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    s.settings.set_default_format(PageFormat::parse(req(p, "format")?)?)?;
    Ok(Output::None)
}

fn search_saved(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    if p.keys().any(|key| !matches!(key.as_str(), "q" | "enabled")) {
        return Err(EngineError::BadParam("expected q and enabled or no parameters".into()));
    }
    if !p.is_empty() {
        let enabled = parse_opt_bool(p, "enabled")?.ok_or(EngineError::MissingParam("enabled"))?;
        s.set_saved_search(req(p, "q")?, enabled)?;
    }
    Ok(Output::Json(serde_json::json!({"queries": s.saved_searches()})))
}

fn search_query(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let limit = match p.get("limit") {
        Some(l) => l.trim().parse::<usize>().map_err(|_| EngineError::BadParam("limit must be a number".into()))?.min(500),
        None => 40,
    };
    // Every open notebook, the ones opened from another folder too: the window calls this
    // Search all pages (issue #127).
    Ok(Output::Hits(crate::reading::search(s, req(p, "q")?, limit)))
}

/// The tagged notes in a scope: what Find Tags lists in its Tags Summary (issue #166).
fn tags_find(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let limit = match p.get("limit") {
        Some(l) => l.trim().parse::<usize>().map_err(|_| EngineError::BadParam("limit must be a number".into()))?.min(tags::MAX),
        None => 500,
    };
    let only_page = match p.get("page").map(|v| v.trim()) {
        None | Some("" | "false") => false,
        Some("true") => true,
        Some(_) => return Err(EngineError::BadParam("page must be true or false".into())),
    };
    let unchecked = match p.get("unchecked").map(|v| v.trim()) {
        None | Some("" | "false") => false,
        Some("true") => true,
        Some(_) => return Err(EngineError::BadParam("unchecked must be true or false".into())),
    };
    let want = match p.get("tag").map(|t| t.trim()).filter(|t| !t.is_empty()) {
        Some(t) => Some(nocturne_model::Tag::parse(t).ok_or_else(|| EngineError::BadParam(format!("there is no tag called {t}")))?),
        None => None,
    };
    // Without a scope, every open notebook: the ones opened from another folder too.
    let scopes: Vec<PathBuf> = match p.get("scope").map(|x| x.trim()).filter(|x| !x.is_empty()) {
        Some(scope) => vec![s.resolve(scope)?],
        None => tree::child_dirs(s.root()).into_iter().chain(s.opened_elsewhere().iter().cloned()).collect(),
    };
    let mut found = tags::find(&scopes, only_page, tags::MAX);
    found.retain(|t| want.is_none_or(|w| t.tag == w) && (!unchecked || t.done == Some(false)));
    found.truncate(limit);
    Ok(Output::Tagged(found))
}

fn notebook_check(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    Ok(Output::Report(check::check_tree(&path)))
}

fn recovery_params(p: &Params, allowed: &[&str]) -> Result<(), EngineError> {
    if let Some(key) = p.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(EngineError::BadParam(format!("unsupported recovery parameter '{key}'")));
    }
    Ok(())
}

/// A recovery command may operate only on an actual notebook currently open in this
/// session. `resolve` alone also permits closed notebooks and arbitrary inner folders.
fn recovery_notebook(s: &Session, p: &Params) -> Result<PathBuf, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    if !s.tree().iter().any(|node| node.info.kind == NodeKind::Notebook && node.path == path)
        || !tree::read_node(&path).is_some_and(|node| node.kind == NodeKind::Notebook)
    {
        return Err(EngineError::BadParam("path must name an open notebook's root folder".into()));
    }
    Ok(path)
}

fn backup_json(backup: &recovery::Backup) -> serde_json::Value {
    serde_json::json!({"id": backup.id, "created": backup.created, "bytes": backup.bytes, "automatic": backup.automatic, "problem": backup.problem})
}

fn backup_create(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path", "automatic"])?;
    let path = recovery_notebook(s, p)?;
    let automatic = parse_opt_bool(p, "automatic")?.unwrap_or(false);
    let backup = recovery::create_backup(&path, automatic).map_err(|error| StoreError::io("create notebook backup", &path, error))?;
    Ok(Output::Json(backup_json(&backup)))
}

fn backup_list(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path"])?;
    let path = recovery_notebook(s, p)?;
    let backups = recovery::backups(&path).map_err(|error| StoreError::io("list notebook backups", &path, error))?;
    Ok(Output::Json(serde_json::Value::Array(backups.iter().map(backup_json).collect())))
}

fn backup_inspect(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path", "id"])?;
    let path = recovery_notebook(s, p)?;
    let contents = recovery::inspect_backup(&path, req(p, "id")?).map_err(|error| StoreError::io("inspect backup", &path, error))?;
    Ok(Output::Json(serde_json::json!(contents)))
}

fn backup_restore_item(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path", "id", "digest", "entry", "title"])?;
    let path = recovery_notebook(s, p)?;
    let restored = recovery::restore_item(&path, req(p, "id")?, req(p, "digest")?, req(p, "entry")?, req(p, "title")?)
        .map_err(|error| StoreError::io("recover item from backup", &path, error))?;
    Ok(Output::Path(restored))
}

fn backup_restore(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path", "id"])?;
    let path = recovery_notebook(s, p)?;
    let restored = recovery::restore_backup(&path, req(p, "id")?).map_err(|error| StoreError::io("restore notebook backup", &path, error))?;
    // An external notebook's restored sibling must join the open notebooks too.
    Ok(Output::Path(s.open_notebook(&restored)?))
}

fn backup_delete(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path", "id"])?;
    let path = recovery_notebook(s, p)?;
    recovery::delete_backup(&path, req(p, "id")?).map_err(|error| StoreError::io("delete notebook backup", &path, error))?;
    Ok(Output::None)
}

fn conflict_json(conflict: &conflicts::Conflict) -> serde_json::Value {
    serde_json::json!({"path": tree::display_path(&conflict.path), "original": tree::display_path(&conflict.original), "bytes": conflict.bytes, "digest": conflict.digest, "can_recover": conflict.can_recover})
}

fn sync_conflicts(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path"])?;
    let path = recovery_notebook(s, p)?;
    let found = conflicts::list(&path).map_err(|error| StoreError::io("list sync conflicts", &path, error))?;
    Ok(Output::Json(serde_json::Value::Array(found.iter().map(conflict_json).collect())))
}

fn selected_conflict(path: &Path, p: &Params) -> Result<conflicts::Conflict, EngineError> {
    let digest = req(p, "digest")?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(EngineError::BadParam("digest must be an identifier from sync.conflicts".into()));
    }
    conflicts::list(path)
        .map_err(|error| StoreError::io("list sync conflicts", path, error))?
        .into_iter()
        .find(|conflict| conflict.digest == digest)
        .ok_or_else(|| EngineError::BadParam("the conflict changed or is no longer present; run sync.conflicts again".into()))
}

fn sync_conflict_preview(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path", "digest"])?;
    let path = recovery_notebook(s, p)?;
    let conflict = selected_conflict(&path, p)?;
    let (current, incoming) = conflicts::preview(&path, &conflict).map_err(|error| StoreError::io("preview sync conflict", &path, error))?;
    let mut result = conflict_json(&conflict);
    result["current"] = serde_json::json!(current);
    result["incoming"] = serde_json::json!(incoming);
    Ok(Output::Json(result))
}

fn sync_conflict_recover(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path", "digest", "title"])?;
    let path = recovery_notebook(s, p)?;
    let conflict = selected_conflict(&path, p)?;
    let recovered = conflicts::recover(&path, &conflict, req(p, "title")?).map_err(|error| StoreError::io("recover sync conflict", &path, error))?;
    Ok(Output::Path(recovered))
}

fn page_version_preview(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["path", "id"])?;
    let path = s.resolve(req(p, "path")?)?;
    if !s.tree().iter().any(|node| node.info.kind == NodeKind::Notebook && path.starts_with(&node.path))
        || !tree::read_node(&path).is_some_and(|node| node.kind == NodeKind::Page)
    {
        return Err(EngineError::BadParam("path must name a page in an open notebook".into()));
    }
    let preview = page::version_preview(&path, req(p, "id")?)?;
    Ok(Output::Json(serde_json::json!({
        "id": req(p, "id")?,
        "page": {"format": preview.page.format.id(), "title": preview.page.title, "has_title": preview.page.has_title, "body": preview.page.body, "dir": preview.page.dir.map(Dir::id)},
        "ink": preview.ink.iter().map(|(name, svg)| serde_json::json!({"name": name, "svg": svg})).collect::<Vec<_>>(),
        "includes_ink": preview.includes_ink,
    })))
}

fn open_window_panel(p: &Params, panel: &str) -> Result<Output, EngineError> {
    recovery_params(p, &[])?;
    Ok(Output::Json(serde_json::json!({"action": "open", "panel": panel})))
}

fn ui_rotate_picture(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let block = req(p, "block")?.trim().parse::<usize>().map_err(|_| EngineError::BadParam("invalid picture block".into()))?;
    let degrees = req(p, "degrees")?.trim().parse::<i16>().ok().filter(|n| *n != 0 && (-180..=180).contains(n));
    let Some(degrees) = degrees.filter(|_| p.len() == 2) else {
        return Err(EngineError::BadParam("provide a picture block and nonzero whole degrees from -180 to 180".into()));
    };
    Ok(Output::Json(serde_json::json!({"action": "rotate_picture", "block": block, "degrees": degrees})))
}

fn ui_rotate_ink(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let degrees = req(p, "degrees")?.trim().parse::<i16>().ok().filter(|n| *n != 0 && (-180..=180).contains(n));
    let Some(degrees) = degrees.filter(|_| p.len() == 1) else {
        return Err(EngineError::BadParam("rotate ink requires only degrees, a nonzero whole number from -180 to 180".into()));
    };
    Ok(Output::Json(serde_json::json!({"action": "rotate_ink", "degrees": degrees})))
}

fn ui_fit_ink(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &[])?;
    Ok(Output::Json(serde_json::json!({"action": "fit_ink"})))
}

fn ui_arrange_ink(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let operation = req(p, "operation")?.trim();
    if p.len() != 1 || nocturne_ink::arrange::Arrange::parse(operation).is_none() {
        return Err(EngineError::BadParam("arrange ink requires one valid operation".into()));
    }
    Ok(Output::Json(serde_json::json!({"action": "arrange_ink", "operation": operation})))
}

fn ui_flip_ink(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let axis = req(p, "axis")?.trim();
    if p.len() != 1 || !matches!(axis, "horizontal" | "vertical") {
        return Err(EngineError::BadParam("flip ink requires only axis, horizontal or vertical".into()));
    }
    Ok(Output::Json(serde_json::json!({"action": "flip_ink", "axis": axis})))
}

fn ui_undo_page_operation(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "undo_page_operation")
}

fn ui_canvas_settings(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "canvas_settings")
}

fn ui_pencil_wheel(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "pencil_wheel")
}

fn ui_smart_zoom(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "smart_zoom")
}

fn ui_study(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    if p.is_empty() {
        return open_window_panel(p, "study");
    }
    recovery_params(p, &["action"])?;
    let action = req(p, "action")?;
    if !matches!(action, "open" | "cover" | "reveal" | "reset" | "remove" | "exit") {
        return Err(EngineError::BadParam("unknown study action".into()));
    }
    Ok(Output::Json(serde_json::json!({"action":action,"panel":"study"})))
}

fn ui_cover(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "cover")
}

fn ui_pdf_search(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["query"])?;
    let query = req(p, "query")?;
    if query.trim().is_empty() || query.chars().count() > 180 || query.chars().any(char::is_control) {
        return Err(EngineError::BadParam("query must contain 1–180 characters on one line".into()));
    }
    Ok(Output::Json(serde_json::json!({"action":"open","panel":"pdf_search","query":query})))
}

fn ui_pdf_excerpt(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["kind"])?;
    let kind = p.get("kind").map(String::as_str).unwrap_or("text");
    if !matches!(kind, "text" | "figure") {
        return Err(EngineError::BadParam("kind must be text or figure".into()));
    }
    Ok(Output::Json(serde_json::json!({"action":"open","panel":"pdf_excerpt","kind":kind})))
}

fn ui_beta_help(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "beta_help")
}

fn ui_beta_updates(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["mode"])?;
    if let Some(mode) = p.get("mode") {
        let (notify, download) = match mode.as_str() {
            "off" => ("false", "false"),
            "notify" => ("true", "false"),
            "download" => ("true", "true"),
            _ => return Err(EngineError::BadParam("mode must be off, notify or download".into())),
        };
        s.settings.set_many(&[("notify_new_releases", notify), ("download_new_releases", download)])?;
    }
    open_window_panel(&Params::new(), "beta_updates")
}

fn ui_recovery(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "recovery")
}

fn ui_research(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    if p.is_empty() {
        return open_window_panel(p, "research");
    }
    recovery_params(p, &["view"])?;
    let view = req(p, "view")?;
    if !matches!(view, "concepts" | "dependencies" | "annotations" | "graph") {
        return Err(EngineError::BadParam("unknown research view".into()));
    }
    Ok(Output::Json(serde_json::json!({"action":"open","panel":"research","view":view})))
}

fn ui_math_symbols(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "math_symbols")
}

fn ui_matrix(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "matrix")
}

fn ui_copy_page_latex(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &[])?;
    Ok(Output::Json(serde_json::json!({"action":"copy","format":"latex"})))
}

fn ui_align_equation(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &[])?;
    Ok(Output::Json(serde_json::json!({"action":"align","panel":"equation"})))
}

fn ui_proof_fold(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    recovery_params(p, &["block"])?;
    let block =
        p.get("block").map(|raw| raw.parse::<usize>().map_err(|_| EngineError::BadParam("invalid proof heading block index".into()))).transpose()?;
    Ok(Output::Json(serde_json::json!({"action":"toggle","panel":"proof","block":block})))
}

fn ui_citations(_s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    open_window_panel(p, "citations")
}

/// Which way a whole page reads. Without `dir`, it reports; with it, it sets.
fn page_direction(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let Some(want) = p.get("dir").map(|d| d.trim().to_ascii_lowercase()) else {
        return Ok(Output::Text(page::direction(&path)?.map(Dir::id).unwrap_or("auto").to_string()));
    };
    let want = match want.as_str() {
        "rtl" => Some(Dir::Rtl),
        "ltr" => Some(Dir::Ltr),
        "auto" | "" | "none" => None,
        _ => return Err(EngineError::BadParam("dir must be rtl, ltr or auto".into())),
    };
    page::set_direction(&path, want)?;
    Ok(Output::Text(want.map(Dir::id).unwrap_or("auto").to_string()))
}

/// The boxes a page's blocks are arranged in. Without `boxes`, it reports them.
fn page_containers(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let Some(want) = p.get("boxes") else {
        return Ok(Output::Text(nocturne_model::container::write(&page::containers(&path)?)));
    };
    let boxes = nocturne_model::container::parse(want);
    if boxes.is_empty() && !want.trim().is_empty() {
        return Err(EngineError::BadParam("boxes is x,y,width,blocks per container, separated by semicolons".into()));
    }
    page::set_containers(&path, &boxes)?;
    Ok(Output::Text(nocturne_model::container::write(&boxes)))
}

fn page_canvas_layout(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let dir = s.resolve(req(p, "path")?)?;
    let layout = if let Some(value) = p.get("layout") {
        let layout = page::CanvasLayout::parse(value).ok_or_else(|| {
            EngineError::BadParam(
                "layout must be infinite, portrait, landscape, letter-portrait, letter-landscape, a3-portrait, a3-landscape, square, or widescreen"
                    .into(),
            )
        })?;
        page::set_canvas_layout(&dir, layout)?;
        layout
    } else {
        page::canvas_layout(&dir)?
    };
    Ok(Output::Text(layout.id().into()))
}

fn view_zoom_lock(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let now = s.settings.get("zoom_locked").as_deref() == Some("true");
    let locked = switch_param(p, "enabled", now)?;
    s.settings.set("zoom_locked", if locked { "true" } else { "false" })?;
    Ok(Output::Json(serde_json::json!({ "zoom_locked": locked })))
}

fn view_minimap(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let mode = req(p, "mode")?;
    let (show, collapsed) = match mode {
        "collapsed" => ("true", "true"),
        "expanded" => ("true", "false"),
        "hidden" => ("false", "false"),
        _ => return Err(EngineError::BadParam("mode must be collapsed, expanded, or hidden".into())),
    };
    s.settings.set_many(&[("show_minimap", show), ("minimap_collapsed", collapsed)])?;
    Ok(Output::Json(serde_json::json!({ "mode": mode })))
}

fn view_tablet_tools(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let minimized = match req(p, "minimized")? {
        "true" => true,
        "false" => false,
        _ => return Err(EngineError::BadParam("minimized must be true or false".into())),
    };
    s.settings.set("tablet_tools_minimized", if minimized { "true" } else { "false" })?;
    Ok(Output::Json(serde_json::json!({ "minimized": minimized })))
}

fn page_paper(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let (paper, colour, rules) = (p.get("paper"), p.get("color"), p.get("rules"));
    // The colour of the lines, which a page given none draws in the theme's grey (issue #288).
    // Reported after the paper and the colour only when the page has one, so the answer a
    // page without it gives stays the two words it always was.
    let with_rules = |text: String, rules: Option<String>| match rules {
        Some(r) => format!("{text} {r}"),
        None => text,
    };
    // Validate the entire colour request before writing either part.
    if let Some(want) = colour.map(|s| s.trim())
        && !matches!(want, "" | "none")
        && nocturne_model::PaperColor::parse(want).is_none()
    {
        return Err(EngineError::BadParam(format!("'{want}' is not one of the page colours")));
    }
    if let Some(want) = rules.map(|s| s.trim())
        && !matches!(want, "" | "none")
        && nocturne_model::NodeColor::parse(want).is_none()
    {
        return Err(EngineError::BadParam(format!("'{want}' is not one of the page colours")));
    }
    fn change(value: Option<&String>) -> Option<Option<&str>> {
        value.map(|value| {
            let value = value.trim();
            (!matches!(value, "" | "none")).then_some(value)
        })
    }
    let (paper, colour, rules) = page::update_appearance(&path, change(paper), change(colour), change(rules))?;
    let text = format!("{} {}", paper.unwrap_or_else(|| "none".into()), colour.unwrap_or_else(|| "none".into()));
    Ok(Output::Text(with_rules(text, rules)))
}

fn page_columns(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let Some(want) = p.get("widths") else {
        return Ok(Output::Text(nocturne_model::tablecols::write(&page::table_columns(&path)?)));
    };
    let widths = nocturne_model::tablecols::parse(want);
    if widths.is_empty() && !want.trim().is_empty() {
        return Err(EngineError::BadParam(
            "widths is block:w,w,w per table, separated by semicolons, with a ! for a table whose borders are hidden, and block@row.column=l|c|r~colour for aligned and shaded cells".into(),
        ));
    }
    page::set_table_columns(&path, &widths)?;
    Ok(Output::Text(nocturne_model::tablecols::write(&widths)))
}

fn page_justify(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let Some(want) = p.get("blocks") else {
        return Ok(Output::Text(nocturne_model::justify::write(&page::justified(&path)?)));
    };
    let marked = nocturne_model::justify::parse(want);
    if marked.is_empty() && !want.trim().is_empty() {
        return Err(EngineError::BadParam(
            "blocks is the paragraphs' positions among the page's blocks, separated by commas, each with an optional :low, :medium or :high".into(),
        ));
    }
    page::set_justified(&path, &marked)?;
    Ok(Output::Text(nocturne_model::justify::write(&marked)))
}

/// Opens a notebook that lives outside the notebooks folder, keeping the open ones.
fn notebook_open(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = std::path::PathBuf::from(req(p, "path")?);
    Ok(Output::Path(s.open_notebook(&path)?))
}

fn open_page(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Path(s.page_to_show(req(p, "path")?)?))
}

/// Puts a notebook away again. The folder and its notes are untouched.
fn notebook_close(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = std::path::PathBuf::from(req(p, "path")?);
    let closed = s.close_notebook(&path);
    Ok(Output::Text(if closed { "closed".into() } else { "that notebook is not open".into() }))
}

fn tree_refresh(s: &mut Session, _p: &Params) -> Result<Output, EngineError> {
    s.refresh();
    Ok(Output::Count(s.tree().iter().map(|n| n.count()).sum()))
}

/// One line per node: the title indented by its depth, what it is, and the path
/// every other command takes.
fn tree_line(n: &tree::Node, root: &std::path::Path, depth: usize, out: &mut String) {
    let fmt = n.info.format.map(|f| format!(", {}", f.short())).unwrap_or_default();
    let path = n.path.strip_prefix(root).unwrap_or(&n.path).to_string_lossy().replace('\\', "/");
    out.push_str(&format!("{}{}  [{}{}]  {}\n", "  ".repeat(depth), n.info.title, n.info.kind.id(), fmt, path));
    for c in &n.children {
        tree_line(c, root, depth + 1, out);
    }
}

fn tree_read(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let mut out = String::new();
    match p.get("path").map(String::as_str).filter(|t| !t.trim().is_empty()) {
        Some(path) => {
            let dir = s.resolve(path)?;
            let node = tree::load_tree(&dir).ok_or_else(|| StoreError::NotFound(path.to_string()))?;
            tree_line(&node, s.root(), 0, &mut out);
        }
        None => {
            for n in s.tree() {
                tree_line(n, s.root(), 0, &mut out);
            }
        }
    }
    Ok(Output::Text(out.trim_end().to_string()))
}

fn ink_toggle_eraser(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let mode = match p.get("mode").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        None => EraserToggleMode::Toggle,
        Some(raw) => EraserToggleMode::parse(raw)?,
    };
    let state = s.toggle_eraser(mode);
    Ok(Output::Json(state.to_json()))
}

fn ink_finger_drawing(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let enabled = match p.get("enabled").map(|v| v.trim().to_ascii_lowercase()) {
        None => s.toggle_finger_drawing(),
        Some(ref v) if v.is_empty() || v == "toggle" => s.toggle_finger_drawing(),
        Some(ref v) if v == "true" => {
            s.set_finger_drawing(true);
            true
        }
        Some(ref v) if v == "false" => {
            s.set_finger_drawing(false);
            false
        }
        Some(_) => return Err(EngineError::BadParam("enabled must be true, false, or toggle".into())),
    };
    Ok(Output::Json(serde_json::json!({ "finger_drawing": enabled })))
}

/// `true`, `false`, or (when missing, empty or `toggle`) the opposite of `now`.
pub(crate) fn switch_param(p: &Params, key: &str, now: bool) -> Result<bool, EngineError> {
    match p.get(key).map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        None | Some("" | "toggle") => Ok(!now),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(EngineError::BadParam(format!("{key} must be true, false, or toggle"))),
    }
}

fn ink_eraser_mode(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let now = s.ink_options().eraser_kind;
    let kind = match p.get("mode").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        None | Some("" | "toggle") => match now {
            crate::EraserKind::Object => crate::EraserKind::Pixel,
            crate::EraserKind::Pixel => crate::EraserKind::Object,
        },
        Some(raw) => crate::EraserKind::parse(raw).ok_or_else(|| EngineError::BadParam("mode must be object, pixel, or toggle".into()))?,
    };
    s.set_eraser_kind(kind);
    Ok(Output::Json(serde_json::json!({ "eraser_mode": kind.id() })))
}

fn ink_eraser_width(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let bad = || EngineError::BadParam("width must be s, m, l, xl, or points from 2 to 80".into());
    let width = p.get("width").and_then(|raw| crate::InkOptions::parse_width(raw)).ok_or_else(bad)?;
    if !s.set_eraser_width(width) {
        return Err(bad());
    }
    Ok(Output::Json(serde_json::json!({ "eraser_width": width })))
}

fn ui_writing_options(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let mut options = s.studio_options();
    for (key, option) in [
        ("left_handed", &mut options.left_handed),
        ("auto_hide", &mut options.auto_hide),
        ("tap_gestures", &mut options.tap_gestures),
        ("swipe_recents", &mut options.swipe_recents),
    ] {
        if let Some(value) = parse_opt_bool(p, key)? {
            *option = value;
        }
    }
    if options != s.studio_options() {
        s.save_writing_options(options)?;
    }
    Ok(Output::Json(serde_json::json!({
        "left_handed": options.left_handed,
        "auto_hide": options.auto_hide,
        "tap_gestures": options.tap_gestures,
        "swipe_recents": options.swipe_recents,
    })))
}

fn ui_toolbar_dock(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    if p.get("edge").map(String::as_str) == Some("floating") {
        s.save_pencil_placement(None)?;
        return Ok(Output::Json(serde_json::json!({ "toolbar_dock": "floating" })));
    }
    let bad = || EngineError::BadParam("edge must be floating, bottom, top, left, or right".into());
    let dock = p.get("edge").and_then(|raw| crate::ToolbarDock::parse(raw)).ok_or_else(bad)?;
    s.save_pencil_placement(Some(dock))?;
    Ok(Output::Json(serde_json::json!({ "toolbar_dock": dock.id() })))
}

fn ink_configure_tools(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    if let Some(raw) = p.get("tools") {
        let roster = crate::DockRoster::parse(raw).map_err(|why| {
            EngineError::BadParam(format!("tools: {why}; the tools are write, pens, eraser, lasso, select, shapes, picture, math_ocr, and history"))
        })?;
        s.set_dock_roster(roster);
    }
    Ok(Output::Json(serde_json::json!({ "tools": s.studio_options().roster.write() })))
}

fn ui_library_view(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    if let Some(raw) = p.get("view") {
        let trimmed = raw.trim();
        let next = if trimmed.eq_ignore_ascii_case("toggle") {
            match s.library_view() {
                crate::LibraryView::StudioGrid => crate::LibraryView::ClassicTree,
                crate::LibraryView::ClassicTree => crate::LibraryView::StudioGrid,
            }
        } else {
            crate::LibraryView::parse(trimmed).ok_or_else(|| EngineError::BadParam("view must be studio_grid, classic_tree, or toggle".into()))?
        };
        s.set_library_view(next);
    }
    Ok(Output::Json(serde_json::json!({ "library_view": s.library_view().id() })))
}

fn ui_layout_mode(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    if let Some(raw) = p.get("mode") {
        let mode =
            crate::UiLayoutMode::parse(raw).ok_or_else(|| EngineError::BadParam("mode must be tablet_studio or a legacy layout name".into()))?;
        let _ = s.settings.set(crate::StudioOptions::LAYOUT_MODE_KEY, mode.id());
    }
    Ok(Output::Json(serde_json::json!({ "layout_mode": s.layout_mode().id() })))
}

fn ink_hold_to_straighten(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let enabled = switch_param(p, "enabled", s.ink_options().hold_to_straighten)?;
    s.set_hold_to_straighten(enabled);
    Ok(Output::Json(serde_json::json!({ "hold_to_straighten": enabled })))
}

fn node_format(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let dir = s.resolve(req(p, "path")?)?;
    let raw = req(p, "format")?.trim().to_ascii_lowercase();
    let fmt = match raw.as_str() {
        "none" | "inherit" | "auto" => None,
        other => Some(PageFormat::parse(other)?),
    };
    ops::set_node_format(&dir, fmt)?;
    Ok(Output::None)
}

pub(crate) fn parse_opt_bool(p: &Params, key: &'static str) -> Result<Option<bool>, EngineError> {
    match p.get(key).map(|v| v.trim().to_ascii_lowercase()) {
        None => Ok(None),
        Some(v) if v.is_empty() => Ok(None),
        Some(v) if v == "true" => Ok(Some(true)),
        Some(v) if v == "false" => Ok(Some(false)),
        Some(_) => Err(EngineError::BadParam(format!("{key} must be true or false"))),
    }
}

fn sync_status_json(s: &Session) -> Result<serde_json::Value, EngineError> {
    use crate::sync::SyncProvider;
    let (last_unix, last_summary) = crate::sync::SyncConfig::last_sync_info(&s.settings);
    let provider = SyncProvider::load(&s.settings);
    if provider != SyncProvider::KDrive {
        let linked = matches!(&provider, SyncProvider::GoogleDrive { library, .. } if *library == crate::sync::drive_library_key(s.root()));
        return Ok(serde_json::json!({
            "provider": if linked { "google_drive" } else { "off" },
            "supported": crate::sync::drive_available(),
            "connected": linked,
            "auto_sync": linked && matches!(provider, SyncProvider::GoogleDrive { auto_sync: true, .. }),
            "propagate_deletes": false,
            "last_sync_unix": last_unix,
            "last_sync_summary": last_summary,
        }));
    }
    let cfg = crate::sync::SyncConfig::load(&s.settings);
    let has_token = s.sync_secrets().get_secret(crate::sync::KDRIVE_TOKEN_KEY).map(|opt| opt.is_some()).unwrap_or(false);
    Ok(serde_json::json!({
        "provider": "kdrive",
        "connected": has_token,
        "supported": s.sync_http().is_supported() && s.sync_secrets().is_supported(),
        "has_token": has_token,
        "endpoint": cfg.endpoint,
        "drive_id": cfg.drive_id,
        "remote_path": cfg.remote_path,
        "auto_sync": cfg.auto_sync,
        "markdown_default": cfg.markdown_default,
        "propagate_deletes": cfg.propagate_deletes,
        "last_sync_unix": last_unix,
        "last_sync_summary": last_summary,
    }))
}

fn sync_status(s: &mut Session, _p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Json(sync_status_json(s)?))
}

fn sync_configure(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    use crate::sync::SyncProvider;
    let provider = p.get("provider").map(String::as_str);
    match provider {
        Some("off") => {
            SyncProvider::Off.save(&s.settings).map_err(|e| EngineError::BadParam(e.to_string()))?;
            return Ok(Output::Json(sync_status_json(s)?));
        }
        Some("google_drive") => {
            let document = p.get("sync_file").ok_or_else(|| EngineError::BadParam("Choose a Nocturne sync file.".into()))?;
            let auto_sync = parse_opt_bool(p, "auto_sync")?.unwrap_or(false);
            let library = crate::sync::drive_library_key(s.root());
            let prepared = s.drive_selection.take().and_then(|v| v.for_document(document, &library));
            let archive_id = match (prepared, SyncProvider::load(&s.settings)) {
                (Some(id), _) => id,
                (None, SyncProvider::GoogleDrive { document: active, library: previous, archive_id, .. })
                    if active == *document && previous == library =>
                {
                    archive_id
                }
                _ => crate::sync::inspect_drive_document(s.root(), document)
                    .map_err(|e| EngineError::BadParam(e.to_string()))?
                    .for_document(document, &library)
                    .ok_or_else(|| EngineError::BadParam("The notebooks folder changed. Select the file again.".into()))?,
            };
            SyncProvider::GoogleDrive { document: document.clone(), auto_sync, library, archive_id }
                .save(&s.settings)
                .map_err(|e| EngineError::BadParam(e.to_string()))?;
            return Ok(Output::Json(sync_status_json(s)?));
        }
        Some("kdrive") | None => {}
        Some(_) => return Err(EngineError::BadParam("Choose google_drive, kdrive or off.".into())),
    }
    if p.contains_key("sync_file") {
        return Err(EngineError::BadParam("Choose Google Drive to use a sync file.".into()));
    }
    let mut cfg = crate::sync::SyncConfig::load(&s.settings);
    if let Some(ep) = p.get("endpoint").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        cfg.endpoint = ep.trim_end_matches('/').to_string();
    }
    if let Some(drive_raw) = p.get("drive_id") {
        cfg.drive_id = crate::sync::parse_drive_id_input(drive_raw).map_err(EngineError::BadParam)?;
    }
    if let Some(remote) = p.get("remote_path").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        cfg.remote_path = crate::sync::normalize_remote_path(remote);
    }
    if let Some(auto_sync) = parse_opt_bool(p, "auto_sync")? {
        cfg.auto_sync = auto_sync;
    }
    if let Some(md) = parse_opt_bool(p, "markdown_default")? {
        cfg.markdown_default = md;
    }
    if let Some(del) = parse_opt_bool(p, "propagate_deletes")? {
        cfg.propagate_deletes = del;
    }
    let clear_token = parse_opt_bool(p, "clear_token")?.unwrap_or(false);
    let convert_md = parse_opt_bool(p, "convert_notebooks_to_markdown")?.unwrap_or(false);

    if clear_token {
        s.sync_secrets().delete_secret(crate::sync::KDRIVE_TOKEN_KEY).map_err(|e| EngineError::BadParam(e.to_string()))?;
    } else if let Some(tok) = p.get("token").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        s.sync_secrets().set_secret(crate::sync::KDRIVE_TOKEN_KEY, tok).map_err(|e| EngineError::BadParam(e.to_string()))?;
    }

    cfg.save(&s.settings).map_err(|e| EngineError::BadParam(e.to_string()))?;
    if provider == Some("kdrive") {
        SyncProvider::KDrive.save(&s.settings).map_err(|e| EngineError::BadParam(e.to_string()))?;
    }
    if cfg.markdown_default {
        s.settings.set_default_format(PageFormat::Cmgfm)?;
    }
    if convert_md {
        for dir in tree::child_dirs(s.root()) {
            let folder = tree::folder_name(&dir);
            if folder.eq_ignore_ascii_case("welcome-to-nocturne") {
                continue;
            }
            if tree::read_node(&dir).is_some_and(|n| n.kind == NodeKind::Notebook) {
                let _ = ops::set_node_format(&dir, Some(PageFormat::Cmgfm));
                clear_descendant_format_overrides(&dir);
            }
        }
    }
    Ok(Output::Json(sync_status_json(s)?))
}

fn clear_descendant_format_overrides(parent: &Path) {
    for child in tree::child_dirs(parent) {
        if let Some(info) = tree::read_node(&child)
            && matches!(info.kind, NodeKind::SectionGroup | NodeKind::Section)
        {
            if info.format.is_some() {
                let _ = ops::set_node_format(&child, None);
            }
            clear_descendant_format_overrides(&child);
        }
    }
}

fn sync_now(s: &mut Session, _p: &Params) -> Result<Output, EngineError> {
    let mut cfg = crate::sync::SyncConfig::load(&s.settings);
    let http = s.sync_http();
    let secrets = s.sync_secrets();
    let report = crate::sync::run_sync_blocking(s.root(), &s.settings, &mut cfg, http.as_ref(), secrets.as_ref(), None)
        .map_err(|e| EngineError::BadParam(e.to_string()))?;
    Ok(Output::Json(report.to_json()))
}

static REGISTRY: &[CommandSpec] = &[
    CommandSpec {
        id: "notebook.create",
        label: "New notebook",
        params: "name (required): the notebook's title\nformat (optional): html or cmgfm; default: the global setting\nempty (optional): true to leave the notebook empty instead of creating the first section and page",
        changes_tree: true,
        run: notebook_create,
    },
    CommandSpec {
        id: "node.create",
        label: "New section group, section or page",
        params: "parent (required): path of the notebook, group, section or page to add to\nkind (required): section-group, section or page\ntitle (required for section-group and section; optional for page, which is created untitled if left out)\nblank (optional): true to start an untitled page without a printed date\nformat (optional): html or cmgfm. For a page, its format; for a group or section, the default for pages below",
        changes_tree: true,
        run: node_create,
    },
    CommandSpec {
        id: "node.demote",
        label: "Make a page a subpage of its preceding sibling",
        params: "path (required): the page to make a subpage",
        changes_tree: true,
        run: node_demote,
    },
    CommandSpec {
        id: "node.promote",
        label: "Promote a subpage to its parent's level",
        params: "path (required): the subpage to promote",
        changes_tree: true,
        run: node_promote,
    },
    CommandSpec {
        id: "node.move",
        label: "Move a page, section or section group into another notebook, section group, section or page",
        params: "path (required): the page, section or section group to move
to (required): where it goes; it is put last there
new_section (optional): when moving a page to a notebook or section group, create a section with this title to receive it",
        changes_tree: true,
        run: node_move,
    },
    CommandSpec {
        id: "node.copy",
        label: "Copy a page, section or section group into another notebook, section group, section or page",
        params: "path (required): the page, section or section group to copy
to (required): where the copy goes; it is put last there, and every node in it gets a new id
new_section (optional): when copying a page to a notebook or section group, create a section with this title to receive it",
        changes_tree: true,
        run: node_copy,
    },
    CommandSpec {
        id: "page.templates",
        label: "List the page templates, built in and saved: one line each, with the id, the category and the name, separated by tabs",
        params: "",
        changes_tree: false,
        run: page_templates_list,
    },
    CommandSpec {
        id: "page.from_template",
        label: "A new page started from a template",
        params: "parent (required): the section (or page, for a subpage) the new page goes in, last
template (required): the template's id, as page.templates lists it (builtin:meeting-notes, saved:lab-report)",
        changes_tree: true,
        run: page_from_template,
    },
    CommandSpec {
        id: "page.save_template",
        label: "Keep a page as a template",
        params: "path (required): the page; its words, boxes, ink, files, paper and colour are kept, not its subpages
name (required): the template's name",
        changes_tree: false,
        run: page_save_template,
    },
    CommandSpec {
        id: "page.remove_template",
        label: "Take away a page saved as a template",
        params: "template (required): the saved template's id (saved:...). Built-in templates cannot be removed",
        changes_tree: false,
        run: page_remove_template,
    },
    CommandSpec {
        id: "node.move_up",
        label: "Move a page up among its siblings",
        params: "path (required): the page to move up",
        changes_tree: true,
        run: node_move_up,
    },
    CommandSpec {
        id: "node.renumber",
        label: "Renumber the pages of a section or page ten apart, keeping their order",
        params: "path (required): the section or page whose child pages are renumbered",
        changes_tree: true,
        run: node_renumber,
    },
    CommandSpec {
        id: "node.move_down",
        label: "Move a page down among its siblings",
        params: "path (required): the page to move down",
        changes_tree: true,
        run: node_move_down,
    },
    CommandSpec {
        id: "node.color",
        label: "Colour a notebook, section group or section",
        params: "path (required): the notebook, group or section\ncolor (required): purple, blue, teal, green, yellow, orange, red, magenta, gray, or none for the theme's own colour",
        changes_tree: true,
        run: node_color,
    },
    CommandSpec {
        id: "node.format",
        label: "Set the default page format for a notebook, section group or section",
        params: "path (required): the notebook, group or section\nformat (required): html, cmgfm, or none to inherit the parent or global format",
        changes_tree: true,
        run: node_format,
    },
    CommandSpec {
        id: "node.delete",
        label: "Move a page, section or group into its notebook's recycle bin",
        params: "path (required): the page, section or group to recycle\nreceipt: set true to return the recycle-bin id instead of the node count",
        changes_tree: true,
        run: node_delete,
    },
    CommandSpec {
        id: "notebook.trash",
        label: "Move a library notebook, its backups and deleted pages to Trash",
        params: "path (required): a notebook directly in the library",
        changes_tree: true,
        run: trash_notebook,
    },
    CommandSpec {
        id: "notebook.trashed",
        label: "List deleted notebooks in this library",
        params: "",
        changes_tree: false,
        run: trash_list,
    },
    CommandSpec {
        id: "notebook.restore",
        label: "Restore a notebook from Trash",
        params: "id (required): a receipt returned by notebook.trashed",
        changes_tree: true,
        run: trash_restore,
    },
    CommandSpec {
        id: "notebook.purge",
        label: "Permanently remove a deleted notebook and its local backups",
        params: "id (required): a receipt returned by notebook.trashed",
        changes_tree: true,
        run: trash_purge,
    },
    CommandSpec {
        id: "recycle.list",
        label: "List recycled items in a notebook",
        params: "notebook (required): the notebook whose recycle bin to list",
        changes_tree: false,
        run: recycle_list,
    },
    CommandSpec {
        id: "recycle.restore",
        label: "Restore an item from a notebook's recycle bin",
        params: "notebook (required)\nid (required): an id returned by recycle.list",
        changes_tree: true,
        run: recycle_restore,
    },
    CommandSpec {
        id: "recycle.purge",
        label: "Permanently delete an item from a notebook's recycle bin",
        params: "notebook (required)\nid (required): an id returned by recycle.list",
        changes_tree: true,
        run: recycle_purge,
    },
    CommandSpec {
        id: "node.title",
        label: "Rename the title of a node",
        params: "path (required)\ntitle (required)",
        changes_tree: true,
        run: node_title,
    },
    CommandSpec { id: "page.load", label: "Open a page", params: "path (required): the page", changes_tree: false, run: page_load },
    CommandSpec {
        id: "page.favourite",
        label: "Add or remove pages from the local favourites list",
        params: "path (optional): the page, required unless paths is supplied\npaths (optional): JSON array of page paths instead of path\nenabled (optional): true or false for multiple pages, also toggle (default) for one page",
        changes_tree: false,
        run: page_favourite,
    },
    CommandSpec {
        id: "page.save",
        label: "Save a page",
        params: "path (required): the page\nbody (required): the editable part (inside of the HTML body, or the Markdown after the front matter)",
        changes_tree: false,
        run: page_save,
    },
    CommandSpec {
        id: "page.versions",
        label: "List saved page versions",
        params: "path (required): the page",
        changes_tree: false,
        run: page_versions,
    },
    CommandSpec {
        id: "page.version.preview",
        label: "Preview saved page text and handwriting without restoring them",
        params: "path (required): a page in an open notebook\nid (required): the saved version id from page.versions",
        changes_tree: false,
        run: page_version_preview,
    },
    CommandSpec {
        id: "page.version.restore",
        label: "Restore a saved page version",
        params: "path (required): the page\nid (required): the saved version id from page.versions",
        changes_tree: false,
        run: page_version_restore,
    },
    CommandSpec {
        id: "page.direction",
        label: "Which way a page reads",
        params: "path (required): the page
dir (optional): rtl, ltr, or auto to let every line decide; without it the current setting is reported",
        changes_tree: false,
        run: page_direction,
    },
    CommandSpec {
        id: "page.containers",
        label: "How a page's blocks are arranged in boxes",
        params: "path (required): the page
boxes (optional): x,y,width,blocks per container, separated by semicolons. The counts must add up to the page's blocks. They are written into the page's text as elements around the blocks; empty puts the page back in one column. Without it, the current arrangement is reported",
        changes_tree: false,
        run: page_containers,
    },
    CommandSpec {
        id: "page.canvas_layout",
        label: "Choose the canvas layout for a page",
        params: "path (required): the page\nlayout (optional): infinite, portrait, landscape, letter-portrait, letter-landscape, a3-portrait, a3-landscape, square, or widescreen. Omit to read the current layout",
        changes_tree: false,
        run: page_canvas_layout,
    },
    CommandSpec {
        id: "page.paper",
        label: "The paper a page is drawn on, the colour behind it and the colour of its lines",
        params: "path (required): the page
paper (optional): none (inherit), blank, dots, narrow, college, standard, wide, grid-small, grid-medium, grid-large, grid-huge, craft-lines, craft-grid
color (optional): purple, blue, teal, green, yellow, orange, red, magenta, gray, #RRGGBB for an exact paper colour, or none for the theme
rules (optional): the colour of the rule and grid lines, one of the named colours, or none for the theme's own grey. Without paper or color, the page's own are reported, followed by the lines' colour when it has one",
        changes_tree: false,
        run: page_paper,
    },
    CommandSpec {
        id: "page.columns",
        label: "How wide the columns of a page's tables are, which tables have their borders hidden, and how their cells are aligned and shaded",
        params: "path (required): the page
widths (optional): block:w,w,w per table, separated by semicolons, with a ! after the widths (or on its own, as in 3:!) for a table whose borders are hidden, and block@row.column=a,row.column=a for cells aligned l(eft), c(enter) or r(ight) and shaded with ~ and a colour (purple, blue, teal, green, yellow, orange, red, magenta or gray), as in 2@1.0=c~yellow, with the heading as row 0; empty puts every table back to the usual width, borders, alignment and shading. Without it, the current layout is reported",
        changes_tree: false,
        run: page_columns,
    },
    CommandSpec {
        id: "page.justify",
        label: "Which paragraphs of a page are stretched to fill the column",
        params: "path (required): the page
blocks (optional): the justified paragraphs' positions among the page's blocks, separated by commas, each with an optional strength after a colon (low, medium or high; a number on its own is medium), as in '4, 11:high'; empty draws every paragraph ragged. Without it, the page's own are reported",
        changes_tree: false,
        run: page_justify,
    },
    CommandSpec {
        id: "page.attach",
        label: "Attach a file to a page",
        params: "path (required): the page\nsource (required): a file to copy into the page's assets folder",
        changes_tree: false,
        run: page_attach,
    },
    CommandSpec {
        id: "page.detach",
        label: "Take a file out of a page's folder",
        params: "path (required): the page\nname (required): the file in the page's assets folder, as page.load reports it. The file is deleted; a line that linked to it is left alone",
        changes_tree: false,
        run: page_detach,
    },
    CommandSpec {
        id: "settings.default_format.get",
        label: "Show the global default format",
        params: "",
        changes_tree: false,
        run: default_format_get,
    },
    CommandSpec {
        id: "settings.default_format.set",
        label: "Set the global default format",
        params: "format (required): html or cmgfm",
        changes_tree: false,
        run: default_format_set,
    },
    CommandSpec {
        id: "page.pdf_text",
        label: "Read the text and outline of PDF printouts on a page",
        params: "path (required): a notebook page",
        changes_tree: false,
        run: crate::reading::read,
    },
    CommandSpec {
        id: "page.pdf_highlight",
        label: "Mark a passage in the local PDF text reader",
        params: "path (required): notebook page\nkey (required): text revision from page.pdf_text\nstart (optional): first character\nend (optional): exclusive last character\nremove (optional): true to erase only the specified range\nclear (optional): true to forget all marks on this sheet",
        changes_tree: false,
        run: crate::reading::highlight,
    },
    CommandSpec {
        id: "page.index_ink",
        label: "Make a handwriting transcription searchable without replacing its ink",
        params: "path (required): page with ink\nstrokes (optional): JSON array of stroke indices\ntext (optional): confirmed transcription\nclear (optional): true to forget all of this page's transcriptions",
        changes_tree: false,
        run: crate::reading::index_ink,
    },
    CommandSpec {
        id: "search.saved",
        label: "List, save or remove local library searches",
        params: "q (optional): phrase of 1 to 160 characters, omit all parameters to list saved searches\nenabled (optional): required with q, true to save or false to remove",
        changes_tree: false,
        run: search_saved,
    },
    CommandSpec {
        id: "search.query",
        label: "Search all pages",
        params: "q (required): text to find\nlimit (optional): at most this many hits (default 40, at most 500)",
        changes_tree: false,
        run: search_query,
    },
    CommandSpec {
        id: "page.backlinks",
        label: "Find pages linking to a page",
        params: "path (required): the target page",
        changes_tree: false,
        run: page_links::backlinks,
    },
    CommandSpec {
        id: "page.equations",
        label: "List display equations in open pages",
        params: "",
        changes_tree: false,
        run: page_links::list_equations,
    },
    CommandSpec {
        id: "page.equation_reference",
        label: "Create a link to a display equation",
        params: "path (required): the equation's page\nkey (required): the equation key from page.equations",
        changes_tree: false,
        run: page_links::reference,
    },
    CommandSpec {
        id: "tags.find",
        label: "Find tagged notes",
        params: "scope (optional): a page, section, section group or notebook to look in, relative to the notebooks folder; every open notebook when left out\npage (optional): true to look in the scope page alone, without its subpages\ntag (optional): only this tag, by its id (todo, important, question and the rest)\nunchecked (optional): true for only the To Do items not yet ticked\nlimit (optional): at most this many lines (default 500, at most 2000)",
        changes_tree: false,
        run: tags_find,
    },
    CommandSpec {
        id: "notebook.open",
        label: "Open a notebook or initialize an empty folder",
        params: "path (required): a notebook folder anywhere on this machine, or an empty folder to initialize as a notebook named after the folder. The notebooks already open stay open, and this one is opened again next time",
        changes_tree: true,
        run: notebook_open,
    },
    CommandSpec {
        id: "open.page",
        label: "Find the page to show for a notebook, section group, section or page",
        params: "path (required): relative to the notebooks folder, or a full path. A page is itself; anything else gives its first page. A notebook kept somewhere else is opened first, and one that was put away is opened again",
        changes_tree: true,
        run: open_page,
    },
    CommandSpec {
        id: "notebook.close",
        label: "Put away a notebook without deleting it",
        params: "path (required): the notebook's folder. Nothing is deleted",
        changes_tree: true,
        run: notebook_close,
    },
    CommandSpec {
        id: "notebook.check",
        label: "Check a notebook against the folder rules",
        params: "path (required): the notebook",
        changes_tree: false,
        run: notebook_check,
    },
    CommandSpec {
        id: "backup.create",
        label: "Create a verified local snapshot of one open notebook",
        params: "path (required): the root folder of an open notebook\nautomatic (optional): true for a retained daily snapshot, false for a manual snapshot (default)",
        changes_tree: false,
        run: backup_create,
    },
    CommandSpec {
        id: "backup.list",
        label: "List verified local snapshots and report damaged archives",
        params: "path (required): the root folder of an open notebook",
        changes_tree: false,
        run: backup_list,
    },
    CommandSpec {
        id: "backup.inspect",
        label: "Verify a snapshot and list its pages, attachments and other files",
        params: "path (required): the root folder of an open notebook\nid (required): a snapshot id from backup.list",
        changes_tree: false,
        run: backup_inspect,
    },
    CommandSpec {
        id: "backup.restore_item",
        label: "Recover one page or file as a new page in the notebook",
        params: "path (required): the root folder of an open notebook\nid (required): a snapshot id from backup.list\ndigest (required): the snapshot digest from backup.inspect\nentry (required): a file path from backup.inspect. Pages include ink and assets. Other files become attachments\ntitle (required): a title for the new page, up to 200 characters",
        changes_tree: true,
        run: backup_restore_item,
    },
    CommandSpec {
        id: "backup.restore",
        label: "Restore a snapshot into a new sibling notebook and open it",
        params: "path (required): the root folder of an open notebook\nid (required): a snapshot id from backup.list; the source notebook is preserved",
        changes_tree: true,
        run: backup_restore,
    },
    CommandSpec {
        id: "backup.delete",
        label: "Permanently remove exactly one local notebook snapshot",
        params: "path (required): the root folder of an open notebook\nid (required): a snapshot id from backup.list",
        changes_tree: false,
        run: backup_delete,
    },
    CommandSpec {
        id: "tree.read",
        label: "List the notebooks, sections and pages",
        params: "path (optional): start at this node instead of listing every notebook",
        changes_tree: false,
        run: tree_read,
    },
    CommandSpec { id: "tree.refresh", label: "Reload the tree from disk", params: "", changes_tree: false, run: tree_refresh },
    CommandSpec {
        id: "view.zoom_lock",
        label: "Lock or unlock canvas zoom gestures",
        params: "enabled (optional): true, false or toggle (default)",
        changes_tree: false,
        run: view_zoom_lock,
    },
    CommandSpec {
        id: "view.minimap",
        label: "Collapse, expand or hide the canvas minimap",
        params: "mode (required): collapsed, expanded or hidden",
        changes_tree: false,
        run: view_minimap,
    },
    CommandSpec {
        id: "view.tablet_tools",
        label: "Minimize or expand the Tablet Studio tools",
        params: "minimized (required): true or false",
        changes_tree: false,
        run: view_tablet_tools,
    },
    CommandSpec {
        id: "ink.toggle_eraser",
        label: "Toggle eraser",
        params: "mode (optional): toggle, eraser, or pen; default: toggle",
        changes_tree: false,
        run: ink_toggle_eraser,
    },
    CommandSpec {
        id: "ink.finger_drawing",
        label: "Toggle finger drawing",
        params: "enabled (optional): true, false, or toggle; default: toggle",
        changes_tree: false,
        run: ink_finger_drawing,
    },
    CommandSpec {
        id: "ink.eraser_mode",
        label: "Choose what the eraser takes",
        params: "mode (optional): object (the whole stroke), pixel (only what is under the eraser), or toggle; default: toggle",
        changes_tree: false,
        run: ink_eraser_mode,
    },
    CommandSpec {
        id: "ink.eraser_width",
        label: "Set the eraser's size",
        params: "width: xs, s, m, l, xl, xxl, xxxl, or points across from 2 to 80",
        changes_tree: false,
        run: ink_eraser_width,
    },
    CommandSpec {
        id: "ink.hold_to_straighten",
        label: "Snap a hand-drawn line or shape when the pen is held still",
        params: "enabled (optional): true, false, or toggle; default: toggle",
        changes_tree: false,
        run: ink_hold_to_straighten,
    },
    CommandSpec {
        id: "ink.math_ocr_toggle",
        label: "Turn handwritten equation recognition on or off",
        params: "enabled (optional): true, false, or toggle; default: toggle",
        changes_tree: false,
        run: crate::ocr::commands::toggle,
    },
    CommandSpec {
        id: "ink.handwriting_ocr_toggle",
        label: "Turn general handwriting-to-text recognition on or off",
        params: "enabled (optional): true, false, or toggle; default: toggle",
        changes_tree: false,
        run: crate::ocr::commands::toggle_handwriting,
    },
    CommandSpec {
        id: "ink.math_ocr_configure",
        label: "Choose the service that reads handwritten equations, and give it its key",
        params: "provider (optional): apple_vision, local_model, anthropic, gemini, openai, mathpix, or custom\nendpoint (optional): the service's address, https only unless it is on this machine; default for the service's own\nmodel (optional): the model to ask; default for the service's own\nkey (optional): the service's key, kept outside the settings file and never shown\napp_id (optional): the app id Mathpix needs beside its key\nclear_key (optional): true forgets the key\nwithout parameters, reports the settings",
        changes_tree: false,
        run: crate::ocr::commands::configure,
    },
    CommandSpec {
        id: "ink.math_ocr_convert",
        label: "Read a page's handwritten equation or text (sends a picture of the ink to the chosen service)",
        params: "path (required): the page\nstrokes (optional): which strokes, by position, comma separated; default: all of them\nmode (optional): math (default) or handwriting",
        changes_tree: false,
        run: crate::ocr::commands::convert,
    },
    CommandSpec {
        id: "ink.math_ocr_remove_model",
        label: "Remove the downloaded on-device math recognition model files",
        params: "",
        changes_tree: false,
        run: crate::ocr::commands::remove_model,
    },
    CommandSpec {
        id: "ink.configure_tools",
        label: "Choose the tools on the Tablet Studio tool bar",
        params: "tools (optional): the tools in order, comma separated, a minus before one to hide it (write, pens, eraser, lasso, select, shapes, picture, math_ocr, history); without it, reports the list",
        changes_tree: false,
        run: ink_configure_tools,
    },
    CommandSpec {
        id: "ui.rotate_picture",
        label: "Rotate one local picture on the active page and preserve the original file",
        params: "block (required): zero-based picture block index; degrees (required): whole degrees clockwise from -180 to 180, excluding zero",
        changes_tree: false,
        run: ui_rotate_picture,
    },
    CommandSpec {
        id: "ui.rotate_ink",
        label: "Rotate the current ink selection in the active window",
        params: "degrees (required): whole degrees clockwise from -180 to 180, excluding zero",
        changes_tree: false,
        run: ui_rotate_ink,
    },
    CommandSpec {
        id: "ui.arrange_ink",
        label: "Group, lock, layer, align, distribute or nudge selected ink in the active window",
        params: "operation (required): group, ungroup, lock, unlock, front, back, left, center, right, top, middle, bottom, distribute_x, distribute_y, nudge_left, nudge_right, nudge_up or nudge_down",
        changes_tree: false,
        run: ui_arrange_ink,
    },
    CommandSpec {
        id: "ui.flip_ink",
        label: "Flip the current ink selection in the active window",
        params: "axis (required): horizontal or vertical",
        changes_tree: false,
        run: ui_flip_ink,
    },
    CommandSpec {
        id: "ui.fit_ink",
        label: "Snap selected ink to one editable shape, including multi-stroke arrows and polygons",
        params: "",
        changes_tree: false,
        run: ui_fit_ink,
    },
    CommandSpec {
        id: "ui.undo_page_operation",
        label: "Undo the most recent page move, rename or deletion",
        params: "",
        changes_tree: false,
        run: ui_undo_page_operation,
    },
    CommandSpec {
        id: "ui.canvas_settings",
        label: "Open canvas preferences",
        params: "",
        changes_tree: false,
        run: ui_canvas_settings,
    },
    CommandSpec {
        id: "ui.pencil_wheel",
        label: "Open the Pencil shortcut wheel",
        params: "",
        changes_tree: false,
        run: ui_pencil_wheel,
    },
    CommandSpec {
        id: "ui.smart_zoom",
        label: "Toggle smart zoom",
        params: "",
        changes_tree: false,
        run: ui_smart_zoom,
    },
    CommandSpec {
        id: "ui.study",
        label: "Start or finish studying the current page",
        params: "action (optional): open, cover, reveal, reset, remove or exit",
        changes_tree: false,
        run: ui_study,
    },
    CommandSpec {
        id: "ui.cover",
        label: "Edit the selected notebook cover",
        params: "",
        changes_tree: false,
        run: ui_cover,
    },
    CommandSpec {
        id: "ui.pdf_search",
        label: "Find text or a sheet in the current printout",
        params: "query (required): text or # followed by a sheet number, up to 180 characters",
        changes_tree: false,
        run: ui_pdf_search,
    },
    CommandSpec {
        id: "ui.pdf_excerpt",
        label: "Insert a linked quote or figure from a PDF",
        params: "kind (optional): text or figure",
        changes_tree: false,
        run: ui_pdf_excerpt,
    },
    CommandSpec {
        id: "ui.folio",
        label: "Read or update device canvas and reading preferences",
        params: "header, map (optional): top_left, top_right, bottom_left or bottom_right\npaper (optional): auto, original, warm or night\nsmart_zoom, low_power, reduce_motion, opaque, peek_links, adaptive, quick_undo, quick_redo, quick_fit, quick_settings (optional): true or false\nlayouts (optional): JSON array of three placements for portrait, landscape and split view, with optional header, map and pens keys. Pens: top, bottom, left or right\nreset (optional): true alone to restore defaults",
        changes_tree: false,
        run: crate::folio::configure,
    },
    CommandSpec {
        id: "ui.default_paper",
        label: "Read or update the device's default page colour",
        params: "colour (optional): theme, #RRGGBB, purple, blue, teal, green, yellow, orange, red, magenta or gray. Omit to read the current preference",
        changes_tree: false,
        run: crate::folio::configure_default_paper,
    },
    CommandSpec {
        id: "ui.beta_help",
        label: "Open the interactive guide and feedback panel",
        params: "",
        changes_tree: false,
        run: ui_beta_help,
    },
    CommandSpec {
        id: "ui.beta_updates",
        label: "Review updates and notebook compatibility or set the daily update preference",
        params: "mode? (off|notify|download)",
        changes_tree: false,
        run: ui_beta_updates,
    },
    CommandSpec {
        id: "ui.recovery",
        label: "Open the recovery tools in the active window",
        params: "",
        changes_tree: false,
        run: ui_recovery,
    },
    CommandSpec {
        id: "ui.research",
        label: "Open the research navigator in the active window",
        params: "view (optional): concepts, dependencies, annotations, or graph",
        changes_tree: false,
        run: ui_research,
    },
    CommandSpec {
        id: "ui.math_symbols",
        label: "Open the math symbol palette",
        params: "",
        changes_tree: false,
        run: ui_math_symbols,
    },
    CommandSpec {
        id: "ui.matrix",
        label: "Create or edit a matrix in the equation palette",
        params: "",
        changes_tree: false,
        run: ui_matrix,
    },
    CommandSpec {
        id: "ui.copy_page_latex",
        label: "Copy the current page as LaTeX source",
        params: "",
        changes_tree: false,
        run: ui_copy_page_latex,
    },
    CommandSpec {
        id: "ui.align_equation",
        label: "Align the active display equation at its equals signs",
        params: "",
        changes_tree: false,
        run: ui_align_equation,
    },
    CommandSpec {
        id: "ui.proof_fold",
        label: "Collapse or expand a proof under its heading",
        params: "block (optional): zero-based proof heading block index (defaults to the caret's block)",
        changes_tree: false,
        run: ui_proof_fold,
    },
    CommandSpec {
        id: "ui.citations",
        label: "Open the references and citations library in the active window",
        params: "",
        changes_tree: false,
        run: ui_citations,
    },
    CommandSpec {
        id: "ui.writing_options",
        label: "Read or change handedness, auto-hide and canvas gestures",
        params: "left_handed, auto_hide, tap_gestures, swipe_recents (optional): true or false",
        changes_tree: false,
        run: ui_writing_options,
    },
    CommandSpec {
        id: "ui.toolbar_dock",
        label: "Move the floating pencil case to one edge across all window layouts",
        params: "edge: top, bottom, left, right, or floating to reset to automatic placement",
        changes_tree: false,
        run: ui_toolbar_dock,
    },
    CommandSpec {
        id: "ui.library_view",
        label: "Choose how Tablet Studio shows the notebooks and pages",
        params: "view (optional): studio_grid, classic_tree, or toggle; without it, reports the current view",
        changes_tree: false,
        run: ui_library_view,
    },
    CommandSpec {
        id: "ui.layout_mode",
        label: "Report the Tablet Studio interface layout",
        params: "mode (optional): tablet_studio, tablet, or a legacy layout name; all accepted values report Tablet Studio",
        changes_tree: false,
        run: ui_layout_mode,
    },
    CommandSpec {
        id: "page.annotated_pdf",
        label: "Export all printout sheets with ink and typed notes to a new PDF in the notebooks folder",
        params: "path (required): page\nsheets (required): JSON array of printout frames in page points with src, x, y, width, height\nnotes (optional): JSON array of text, x, y, width, size and optional png and height\nmargin (optional): extra writing space on each side as a percentage of page width, 0 to 100, default 20",
        changes_tree: false,
        run: crate::annotated_pdf::export,
    },
    CommandSpec {
        id: "view.canvas",
        label: "Read a page's local view and bookmarks, remember its position, or manage named views",
        params: "path (required): page\naction (optional): get, remember, bookmark, jump or remove\nname (for bookmark, jump and remove): bookmark name\nview (for remember and bookmark): JSON object with zoom, pan_x, pan_y, scroll and fit_width",
        changes_tree: false,
        run: crate::canvas::canvas,
    },
    CommandSpec {
        id: "view.workspace",
        label: "Resolve a canvas action for a window, or change the recent tabs preference",
        params: "action (required): tabs, focus, split, unsplit, pin, unpin, last_stroke, scratchpad, save_scratchpad or discard_scratchpad\nenabled (for tabs and focus): true or false\npath (for split, pin and last_stroke): page",
        changes_tree: false,
        run: crate::canvas::workspace,
    },
    CommandSpec {
        id: "sync.conflicts",
        label: "List incoming sync conflict copies in one open notebook",
        params: "path (required): the root folder of an open notebook",
        changes_tree: false,
        run: sync_conflicts,
    },
    CommandSpec {
        id: "sync.conflict.preview",
        label: "Preview current and incoming conflict content without changing files",
        params: "path (required): the root folder of an open notebook\ndigest (required): the exact conflict identifier from sync.conflicts",
        changes_tree: false,
        run: sync_conflict_preview,
    },
    CommandSpec {
        id: "sync.conflict.recover",
        label: "Recover an incoming conflict as a new independent page",
        params: "path (required): the root folder of an open notebook\ndigest (required): the exact conflict identifier from sync.conflicts\ntitle (required): a title of 1 to 200 characters for the new page; originals and conflict copies are preserved",
        changes_tree: true,
        run: sync_conflict_recover,
    },
    CommandSpec {
        id: "sync.status",
        label: "Show the active cloud sync provider, settings and last sync summary",
        params: "",
        changes_tree: false,
        run: sync_status,
    },
    CommandSpec {
        id: "sync.configure",
        label: "Configure Google Drive file sync or Infomaniak kDrive sync",
        params: "provider (optional): google_drive, kdrive or off. Selecting off keeps the files on both sides\nsync_file (Google Drive): absolute path to a Nocturne sync document or the system file picker reference\nendpoint (optional): kDrive API base URL (default https://api.infomaniak.com)\ndrive_id (optional): numeric kDrive ID, or auto to detect automatically\nremote_path (optional): folder path inside kDrive (default The Oracle/Nocturne)\nauto_sync (optional): true or false\nmarkdown_default (optional): true or false; when true, sets global default_format to cmgfm\npropagate_deletes (optional): true or false; default false\ntoken (optional): Personal API Token with drive scope, stored only in the secret store\nclear_token (optional): true to remove the stored token\nconvert_notebooks_to_markdown (optional): true to set _node.toml format = cmgfm on existing user notebooks",
        changes_tree: true,
        run: sync_configure,
    },
    CommandSpec {
        id: "sync.now",
        label: "Run a two-way sync for the notebooks folder using the active provider",
        params: "",
        changes_tree: true,
        run: sync_now,
    },
];

pub fn registry() -> &'static [CommandSpec] {
    REGISTRY
}

/// The text of `docs/commands.md`, generated from the registry. A test keeps the file in step.
#[cfg(test)]
fn commands_markdown() -> String {
    let mut out = String::from(
        "# Commands\n\nGenerated from the command registry. Do not edit by hand: run\n`UPDATE_DOCS=1 cargo test -p nocturne-engine commands_doc` to refresh it.\n\
         Every front end (window, `nocturne-cli run`, the control channel) uses these ids.\n\n",
    );
    for c in REGISTRY {
        out.push_str(&format!("## `{}`\n\n{}{}.\n\n", c.id, c.label, if c.changes_tree { " (changes the tree)" } else { "" }));
        if c.params.is_empty() {
            out.push_str("No parameters.\n\n");
        } else {
            out.push_str("Parameters:\n\n");
            for line in c.params.lines() {
                out.push_str(&format!("- {line}\n"));
            }
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::Settings;
    use nocturne_store::testing::TempDir;

    #[test]
    fn commands_doc_matches_the_registry() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/commands.md");
        let want = commands_markdown();
        if std::env::var_os("UPDATE_DOCS").is_some() {
            std::fs::write(&path, &want).expect("write docs/commands.md");
        }
        let have = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert_eq!(have, want, "docs/commands.md is out of date; run with UPDATE_DOCS=1");
    }

    fn session(t: &TempDir) -> Session {
        Session::new(&t.path().join("notebooks"), Settings::at(t.path().join("settings").join("s.toml"))).expect("session")
    }

    fn p(pairs: &[(&str, &str)]) -> Params {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn rotate_ink_accepts_only_explicit_nonzero_angles_for_the_active_window() {
        let t = TempDir::new("rotate-ink");
        let mut s = session(&t);
        for value in [-180, -90, 37, 180] {
            let Output::Json(out) = s.run("ui.rotate_ink", &p(&[("degrees", &value.to_string())])).expect("angle") else {
                panic!("expected rotation instruction")
            };
            assert_eq!(out, serde_json::json!({"action":"rotate_ink", "degrees":value}));
        }
        for bad in ["0", "181", "-181", "0.5", "NaN", ""] {
            assert!(s.run("ui.rotate_ink", &p(&[("degrees", bad)])).is_err());
        }
        assert!(s.run("ui.rotate_ink", &p(&[])).is_err());
        assert!(s.run("ui.rotate_ink", &p(&[("degrees", "45"), ("path", "unrelated")])).is_err());
    }

    #[test]
    fn fit_ink_uses_the_active_selection_only() {
        let t = TempDir::new("fit-ink");
        let mut s = session(&t);
        let Output::Json(out) = s.run("ui.fit_ink", &p(&[])).expect("shape") else { panic!("expected fit instruction") };
        assert_eq!(out, serde_json::json!({"action":"fit_ink"}));
        assert!(s.run("ui.fit_ink", &p(&[("path", "other")])).is_err());
    }

    #[test]
    fn rotate_picture_validates_block_angles_and_rejects_external_paths() {
        let t = TempDir::new("rotate-picture");
        let mut s = session(&t);
        let valid = p(&[("block", "2"), ("degrees", "-37")]);
        let Output::Json(out) = s.run("ui.rotate_picture", &valid).expect("angle") else { panic!("expected instruction") };
        assert_eq!(out, serde_json::json!({"action":"rotate_picture","block":2,"degrees":-37}));
        for args in [
            p(&[("degrees", "37")]),
            p(&[("block", "-1"), ("degrees", "37")]),
            p(&[("block", "1"), ("degrees", "0")]),
            p(&[("block", "1"), ("degrees", "37"), ("src", "other")]),
        ] {
            assert!(s.run("ui.rotate_picture", &args).is_err());
        }
    }

    #[test]
    fn arrange_ink_validates_operations_and_rejects_external_paths() {
        let t = TempDir::new("arrange-ink");
        let mut s = session(&t);
        for (_, op) in nocturne_ink::arrange::Arrange::COMMANDS {
            let Output::Json(out) = s.run("ui.arrange_ink", &p(&[("operation", op)])).expect("arrange") else { panic!("expected instruction") };
            assert_eq!(out, serde_json::json!({"action":"arrange_ink", "operation":op}));
        }
        for args in [p(&[]), p(&[("operation", "scale")]), p(&[("operation", "front"), ("path", "other")])] {
            assert!(s.run("ui.arrange_ink", &args).is_err());
        }
    }

    #[test]
    fn flip_ink_accepts_only_one_explicit_axis() {
        let t = TempDir::new("flip-ink");
        let mut s = session(&t);
        for axis in ["horizontal", "vertical"] {
            let Output::Json(out) = s.run("ui.flip_ink", &p(&[("axis", axis)])).expect("axis") else { panic!("expected flip instruction") };
            assert_eq!(out, serde_json::json!({"action":"flip_ink", "axis":axis}));
        }
        for args in [p(&[]), p(&[("axis", "diagonal")]), p(&[("axis", "vertical"), ("path", "other")])] {
            assert!(s.run("ui.flip_ink", &args).is_err());
        }
    }

    mod recovery_commands {
        use super::*;
        use nocturne_formats::{frontmatter, html};
        use serde_json::{Value, json};
        use std::fs;

        fn fixture(label: &str, format: PageFormat) -> (TempDir, Session, PathBuf, PathBuf) {
            let temp = TempDir::new(label);
            let mut session = session(&temp);
            let Output::Path(notebook) =
                session.run("notebook.create", &p(&[("name", "Notes"), ("format", format.id()), ("empty", "true")])).expect("notebook")
            else {
                panic!("notebook path");
            };
            let Output::Path(page) = session
                .run("node.create", &p(&[("parent", &notebook.to_string_lossy()), ("kind", "page"), ("title", "Research"), ("format", format.id())]))
                .expect("page")
            else {
                panic!("page path");
            };
            (temp, session, notebook, page)
        }

        fn json_run(session: &mut Session, id: &str, values: &[(&str, &str)]) -> Value {
            let Output::Json(value) = session.run(id, &p(values)).expect(id) else { panic!("expected JSON from {id}") };
            value
        }

        fn file_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
            let mut files = BTreeMap::new();
            let mut pending = vec![root.to_path_buf()];
            while let Some(dir) = pending.pop() {
                for entry in fs::read_dir(dir).expect("directory") {
                    let entry = entry.expect("entry");
                    let kind = entry.file_type().expect("file kind");
                    if kind.is_dir() {
                        pending.push(entry.path());
                    } else if kind.is_file() {
                        files.insert(
                            entry.path().strip_prefix(root).expect("relative path").to_path_buf(),
                            fs::read(entry.path()).expect("file bytes"),
                        );
                    }
                }
            }
            files
        }

        fn incoming(page: &Path, format: PageFormat, body: &str) -> PathBuf {
            let source = fs::read_to_string(page.join(format.file_name())).expect("page file");
            let text = match format {
                PageFormat::Html => html::replace_inner(&source, body),
                PageFormat::Cmgfm => format!("{}\n{body}", frontmatter::split_front(&source).0),
            };
            let extension = if format == PageFormat::Html { "html" } else { "md" };
            let path = page.join(format!("index.conflict-1734567890-1.{extension}"));
            fs::write(&path, text).expect("incoming file");
            path
        }

        #[test]
        fn inspect_and_restore_only_reviewed_members_into_new_pages() {
            for format in PageFormat::ALL {
                let (_temp, mut session, notebook, page) = fixture("command-backup-item", format);
                let path = notebook.to_string_lossy();
                page::save_body(&page, "before").expect("save");
                fs::write(page.join("assets/data.txt"), b"original").expect("attachment");
                let snapshot = json_run(&mut session, "backup.create", &[("path", &path)]);
                let id = snapshot["id"].as_str().expect("snapshot id");
                let contents = json_run(&mut session, "backup.inspect", &[("path", &path), ("id", id)]);
                let digest = contents["digest"].as_str().expect("checksum");
                assert_eq!(digest.len(), 64);
                let files = contents["files"].as_array().expect("inventory");
                let entry = files.iter().find(|f| f["page"] == true).expect("page");
                assert_eq!(entry["title"], "Research");
                let note = entry["path"].as_str().expect("page entry");
                let file = files.iter().find(|f| f["attachment"] == true).expect("attachment")["path"].as_str().expect("file entry");
                fs::write(page.join("assets/data.txt"), b"changed").expect("edit");
                page::save_body(&page, "after").expect("resave");
                let current = file_tree(&page);
                let args = |entry: &str| p(&[("path", &path), ("id", id), ("digest", digest), ("entry", entry), ("title", "Recovered")]);
                for key in ["target", "destination", "output"] {
                    let mut params = args(file);
                    params.insert(key.into(), "other".into());
                    assert!(session.run("backup.restore_item", &params).is_err());
                }
                for entry in ["../private", "/other", ".nocturne/backups"] {
                    assert!(session.run("backup.restore_item", &args(entry)).is_err());
                }
                let mut stale = args(note);
                stale.insert("digest".into(), "0".repeat(64));
                assert!(session.run("backup.restore_item", &stale).is_err());
                let Output::Path(copy) = session.run("backup.restore_item", &args(note)).expect("restore page") else {
                    panic!("page path");
                };
                let Output::Path(attachment) = session.run("backup.restore_item", &args(file)).expect("restore file") else {
                    panic!("attachment page path");
                };
                assert_ne!(copy, attachment);
                for new in [&copy, &attachment] {
                    assert_eq!(new.parent(), Some(notebook.as_path()));
                    assert!(session.tree().iter().any(|book| book.children.iter().any(|n| n.path == *new)));
                    assert_eq!(fs::read(new.join("assets/data.txt")).expect("recovered"), b"original");
                    assert_eq!(tree::read_node(new).expect("node").title, "Recovered");
                    assert!(new.join(format.file_name()).is_file());
                }
                assert_eq!(page::load_page(&copy).expect("page").body, "before");
                assert!(page::load_page(&attachment).expect("file").body.contains("assets/data.txt"));
                assert_eq!(file_tree(&page), current);
                session.run("notebook.close", &p(&[("path", &path)])).expect("close");
                assert!(session.run("backup.inspect", &p(&[("path", &path), ("id", id)])).is_err());
                assert!(session.run("backup.restore_item", &args(file)).is_err());
            }
        }

        #[test]
        fn backups_create_list_restore_and_delete_through_the_registry() {
            for format in PageFormat::ALL {
                let (_temp, mut session, notebook, page_path) = fixture("command-backup-workflow", format);
                page::save_body(&page_path, "checkpoint words").expect("saved note");
                let snapshot = json_run(&mut session, "backup.create", &[("path", &notebook.to_string_lossy())]);
                let id = snapshot["id"].as_str().expect("snapshot ID");
                assert_eq!(snapshot["automatic"], false);
                assert!(snapshot["bytes"].as_u64().expect("snapshot bytes") > 0);
                assert!(snapshot["problem"].is_null());
                let listed = json_run(&mut session, "backup.list", &[("path", &notebook.to_string_lossy())]);
                assert_eq!(listed.as_array().expect("backup rows").len(), 1);
                assert_eq!(listed[0]["id"], id);
                page::save_body(&page_path, "current words after backup").expect("current note");
                let current = file_tree(&page_path);
                let Output::Path(restored) =
                    session.run("backup.restore", &p(&[("path", &notebook.to_string_lossy()), ("id", id)])).expect("restore")
                else {
                    panic!("restored notebook path");
                };
                assert_eq!(restored.parent(), notebook.parent());
                assert_ne!(restored, notebook);
                assert!(session.tree().iter().any(|node| node.path == restored));
                assert_ne!(tree::read_node(&restored).expect("restored identity").id, tree::read_node(&notebook).expect("source identity").id);
                let restored_page = restored.join(page_path.strip_prefix(&notebook).expect("relative page"));
                assert_eq!(page::load_page(&restored_page).expect("restored note").body, "checkpoint words");
                assert_eq!(file_tree(&page_path), current, "restoring leaves source text, ink and history unchanged");
                session.run("backup.delete", &p(&[("path", &notebook.to_string_lossy()), ("id", id)])).expect("delete snapshot");
                assert!(
                    json_run(&mut session, "backup.list", &[("path", &notebook.to_string_lossy())]).as_array().expect("empty backup rows").is_empty()
                );
                let automatic = json_run(&mut session, "backup.create", &[("path", &notebook.to_string_lossy()), ("automatic", "true")]);
                assert_eq!(automatic["automatic"], true);
            }
        }

        #[test]
        fn recovery_requires_an_open_notebook_root_and_never_accepts_export_targets() {
            let (temp, mut session, notebook, page_path) = fixture("command-recovery-boundaries", PageFormat::Cmgfm);
            let ordinary = session.root().join("ordinary-folder");
            fs::create_dir(&ordinary).expect("ordinary directory");
            let outside = ops::create_notebook(temp.path(), "Outside", None, &session.settings).expect("outside notebook");
            let before = file_tree(temp.path());
            for command in [
                "backup.create",
                "backup.list",
                "backup.restore",
                "backup.delete",
                "sync.conflicts",
                "sync.conflict.preview",
                "sync.conflict.recover",
            ] {
                for invalid in [session.root().to_path_buf(), ordinary.clone(), page_path.clone(), outside.clone()] {
                    let params = p(&[
                        ("path", &invalid.to_string_lossy()),
                        ("id", "00000000000000000000"),
                        ("digest", &"0".repeat(64)),
                        ("title", "Recovered"),
                    ]);
                    let params = params
                        .into_iter()
                        .filter(|(key, _)| {
                            registry().iter().find(|spec| spec.id == command).is_some_and(|spec| spec.params.contains(&format!("{key} (")))
                        })
                        .collect();
                    assert!(session.run(command, &params).is_err(), "{command} must refuse {invalid:?}");
                }
            }
            assert_eq!(file_tree(temp.path()), before);
            let export = temp.path().join("arbitrary-export.zip");
            assert!(session.run("backup.create", &p(&[("path", &notebook.to_string_lossy()), ("to", &export.to_string_lossy())])).is_err());
            assert!(
                session
                    .run(
                        "backup.restore",
                        &p(&[("path", &notebook.to_string_lossy()), ("id", "00000000000000000000"), ("destination", &export.to_string_lossy())])
                    )
                    .is_err()
            );
            assert!(session.run("backup.create", &p(&[("path", &notebook.to_string_lossy()), ("automatic", "sometimes")])).is_err());
            assert!(!export.exists());
            assert_eq!(file_tree(temp.path()), before);
            assert!(session.close_notebook(&notebook));
            assert!(session.run("backup.list", &p(&[("path", &notebook.to_string_lossy())])).is_err());
            assert!(session.run("page.version.preview", &p(&[("path", &page_path.to_string_lossy()), ("id", "00000000000000000000")])).is_err());

            session.open_notebook(&outside).expect("explicitly open outside notebook");
            let backup = json_run(&mut session, "backup.create", &[("path", &outside.to_string_lossy())]);
            let Output::Path(restored) = session
                .run("backup.restore", &p(&[("path", &outside.to_string_lossy()), ("id", backup["id"].as_str().expect("backup ID"))]))
                .expect("restore external notebook")
            else {
                panic!("restored external notebook");
            };
            assert!(session.opened_elsewhere().contains(&restored));
            assert!(session.tree().iter().any(|node| node.path == restored));
            json_run(&mut session, "backup.list", &[("path", &restored.to_string_lossy())]);
        }

        #[test]
        fn conflict_commands_select_by_digest_preview_without_writes_and_recover_a_new_page() {
            for format in PageFormat::ALL {
                let (_temp, mut session, notebook, page_path) = fixture("command-conflict-workflow", format);
                page::save_body(&page_path, "current local words").expect("original page");
                let incoming_path = incoming(&page_path, format, "incoming remote words");
                let original = file_tree(&page_path);
                let rows = json_run(&mut session, "sync.conflicts", &[("path", &notebook.to_string_lossy())]);
                assert_eq!(rows.as_array().expect("conflict rows").len(), 1);
                assert_eq!(rows[0]["path"], tree::display_path(&incoming_path));
                assert_eq!(rows[0]["can_recover"], true);
                let digest = rows[0]["digest"].as_str().expect("digest");
                let preview = json_run(&mut session, "sync.conflict.preview", &[("path", &notebook.to_string_lossy()), ("digest", digest)]);
                assert!(preview["current"].as_str().expect("current preview").contains("current local words"));
                assert!(preview["incoming"].as_str().expect("incoming preview").contains("incoming remote words"));
                assert_eq!(file_tree(&page_path), original);
                let Output::Path(recovered) = session
                    .run("sync.conflict.recover", &p(&[("path", &notebook.to_string_lossy()), ("digest", digest), ("title", "Recovered note")]))
                    .expect("recover")
                else {
                    panic!("recovered page");
                };
                assert_ne!(recovered, page_path);
                assert_eq!(recovered.parent(), page_path.parent());
                assert_eq!(page::load_page(&recovered).expect("recovered text").body, "incoming remote words");
                assert_ne!(tree::read_node(&recovered).expect("recovered identity").id, tree::read_node(&page_path).expect("source identity").id);
                assert_eq!(file_tree(&page_path), original);
                assert!(session.tree().iter().any(|node| node.children.iter().any(|child| child.path == recovered)));
                incoming(&page_path, format, "a different incoming revision");
                let before_stale_action = file_tree(&notebook);
                assert!(session.run("sync.conflict.preview", &p(&[("path", &notebook.to_string_lossy()), ("digest", digest)])).is_err());
                assert!(
                    session
                        .run("sync.conflict.recover", &p(&[("path", &notebook.to_string_lossy()), ("digest", digest), ("title", "Stale")]))
                        .is_err()
                );
                assert!(
                    session
                        .run("sync.conflict.recover", &p(&[("path", &notebook.to_string_lossy()), ("digest", &"0".repeat(64)), ("title", "Forged")]))
                        .is_err()
                );
                assert!(
                    session
                        .run(
                            "sync.conflict.preview",
                            &p(&[("path", &notebook.to_string_lossy()), ("digest", digest), ("conflict", &incoming_path.to_string_lossy())])
                        )
                        .is_err()
                );
                assert_eq!(file_tree(&notebook), before_stale_action);
            }
        }

        #[test]
        fn page_version_preview_returns_text_and_ink_without_changing_the_page() {
            for format in PageFormat::ALL {
                let (_temp, mut session, notebook, page_path) = fixture("command-page-history-preview", format);
                let initial = page::load_page(&page_path).expect("initial page");
                let ink =
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"https://nocturne.org/ns/ink\"><title>Original handwriting</title></svg>";
                fs::write(page_path.join("ink.svg"), ink).expect("original ink");
                page::save_body(&page_path, "new current text").expect("save");
                let Output::Versions(versions) = session.run("page.versions", &p(&[("path", &page_path.to_string_lossy())])).expect("versions")
                else {
                    panic!("versions")
                };
                let id = &versions.first().expect("checkpoint").id;
                let before = file_tree(&notebook);
                let preview = json_run(&mut session, "page.version.preview", &[("path", &page_path.to_string_lossy()), ("id", id)]);
                assert_eq!(preview["page"]["body"], initial.body);
                assert_eq!(preview["page"]["format"], format.id());
                assert_eq!(preview["includes_ink"], true);
                assert_eq!(preview["ink"], json!([{"name": "ink.svg", "svg": ink}]));
                assert_eq!(file_tree(&notebook), before);
                assert!(session.run("page.version.preview", &p(&[("path", &page_path.to_string_lossy()), ("id", "../../index.md")])).is_err());
                assert_eq!(file_tree(&notebook), before);
            }
        }

        #[test]
        fn folio_settings_are_atomic_and_resettable() {
            let tmp = TempDir::new("folio-options");
            let mut s = session(&tmp);
            let default = json_run(&mut s, "ui.folio", &[]);
            let new = json_run(&mut s, "ui.folio", &[("paper", "warm"), ("map", "bottom_left"), ("low_power", "true")]);
            assert_eq!(new["paper"], "warm");
            assert_eq!(new["low_power"], true);
            for (key, value) in [("paper", "bad"), ("typo", "true"), ("reset", "false"), ("smart_zoom", "maybe")] {
                assert!(s.run("ui.folio", &p(&[(key, value), ("header", "bottom_left")])).is_err());
                assert_eq!(json_run(&mut s, "ui.folio", &[]), new);
            }
            let profiles = r#"[{"header":"bottom_right","pens":"left"},{"map":"bottom_left"},{"pens":"right"}]"#;
            let with_layouts = json_run(&mut s, "ui.folio", &[("layouts", profiles), ("quick_fit", "true")]);
            assert_eq!(with_layouts["quick_fit"], true);
            let options = crate::folio::FolioOptions::load(&s.settings);
            use crate::folio::{Corner, DockEdge, WorkspaceLayout};
            assert_eq!(options.resolved(WorkspaceLayout::Portrait).header, Corner::BottomRight);
            assert_eq!(options.resolved(WorkspaceLayout::Landscape).map, Corner::BottomLeft);
            assert_eq!(options.placement(WorkspaceLayout::Split).pens, Some(DockEdge::Right));
            assert!(s.run("ui.folio", &p(&[("layouts", "[{}]")])).is_err());
            assert_eq!(json_run(&mut s, "ui.folio", &[]), with_layouts);
            assert_eq!(json_run(&mut s, "ui.folio", &[("reset", "true")]), default);
            assert_eq!(json_run(&mut s, "ui.pdf_search", &[("query", "#42")])["query"], "#42");
            for bad in [" ", "a\nb", &"λ".repeat(181)] {
                assert!(s.run("ui.pdf_search", &p(&[("query", bad)])).is_err());
            }
            assert!(s.run("ui.pdf_search", &p(&[("query", "word"), ("path", "other")])).is_err());
            assert_eq!(json_run(&mut s, "ui.pdf_excerpt", &[("kind", "figure")])["kind"], "figure");
            assert!(s.run("ui.pdf_excerpt", &p(&[("kind", "other")])).is_err());
        }

        #[test]
        fn default_paper_is_validated_and_persists_outside_the_notebook() {
            let temp = TempDir::new("command-default-paper");
            let mut s = session(&temp);
            s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook");
            let notebook = file_tree(s.root());
            let folio = json_run(&mut s, "ui.folio", &[("paper", "warm")]);
            let before_read = fs::read(s.settings.path()).expect("settings before read");
            assert_eq!(json_run(&mut s, "ui.default_paper", &[]), json!({"colour": "theme"}));
            assert_eq!(fs::read(s.settings.path()).expect("settings after read"), before_read);

            assert_eq!(json_run(&mut s, "ui.default_paper", &[("colour", "#09aBef")]), json!({"colour": "#09ABEF"}));
            let valid_settings = fs::read(s.settings.path()).expect("saved settings");
            for args in [p(&[("colour", "#abc")]), p(&[("colour", "")]), p(&[("colour", "navy")]), p(&[("colour", "blue"), ("path", "work")])] {
                assert!(matches!(s.run("ui.default_paper", &args), Err(EngineError::BadParam(_))));
                assert_eq!(fs::read(s.settings.path()).expect("settings after invalid value"), valid_settings);
            }

            let mut s = session(&temp);
            assert_eq!(crate::folio::default_paper(&s.settings), Some(nocturne_model::PaperColor::Rgb(9, 171, 239)));
            assert_eq!(json_run(&mut s, "ui.default_paper", &[]), json!({"colour": "#09ABEF"}));
            assert_eq!(json_run(&mut s, "ui.default_paper", &[("colour", " Teal ")]), json!({"colour": "teal"}));
            assert_eq!(crate::folio::default_paper(&s.settings), Some(nocturne_model::PaperColor::Named(NodeColor::Teal)));

            let mut other_device = Session::new(s.root(), Settings::at(temp.path().join("other-device.toml"))).expect("independent preferences");
            assert_eq!(json_run(&mut other_device, "ui.default_paper", &[]), json!({"colour": "theme"}));
            assert_eq!(json_run(&mut s, "ui.default_paper", &[("colour", "theme")]), json!({"colour": "theme"}));
            let mut s = session(&temp);
            assert_eq!(crate::folio::default_paper(&s.settings), None);
            assert_eq!(json_run(&mut s, "ui.folio", &[]), folio);
            assert_eq!(file_tree(s.root()), notebook);
        }

        #[test]
        fn updates_preference_cannot_authorize_installation() {
            let temp = TempDir::new("command-updates");
            let mut session = session(&temp);
            for (mode, notify, download) in [("download", "true", "true"), ("notify", "true", "false"), ("off", "false", "false")] {
                session.run("ui.beta_updates", &p(&[("mode", mode)])).expect("preference");
                assert_eq!(session.settings.get("notify_new_releases").as_deref(), Some(notify));
                assert_eq!(session.settings.get("download_new_releases").as_deref(), Some(download));
            }
            assert!(session.run("ui.beta_updates", &p(&[("mode", "install")])).is_err());
            assert_eq!(session.settings.get("download_new_releases").as_deref(), Some("false"));
        }

        #[test]
        fn panel_commands_are_registered_instructions_without_file_writes() {
            let temp = TempDir::new("command-window-tools");
            let mut session = session(&temp);
            let before = file_tree(temp.path());
            for (id, panel) in [
                ("ui.undo_page_operation", "undo_page_operation"),
                ("ui.canvas_settings", "canvas_settings"),
                ("ui.pencil_wheel", "pencil_wheel"),
                ("ui.smart_zoom", "smart_zoom"),
                ("ui.study", "study"),
                ("ui.cover", "cover"),
                ("ui.beta_help", "beta_help"),
                ("ui.beta_updates", "beta_updates"),
                ("ui.recovery", "recovery"),
                ("ui.research", "research"),
                ("ui.citations", "citations"),
                ("ui.math_symbols", "math_symbols"),
                ("ui.matrix", "matrix"),
            ] {
                assert_eq!(json_run(&mut session, id, &[]), json!({"action": "open", "panel": panel}));
                assert!(!registry().iter().find(|spec| spec.id == id).expect("registered panel command").changes_tree);
                assert!(session.run(id, &p(&[("path", "arbitrary-file")])).is_err());
            }
            assert_eq!(json_run(&mut session, "ui.research", &[("view", "graph")])["view"], "graph");
            assert!(session.run("ui.research", &p(&[("view", "typo")])).is_err());
            assert_eq!(json_run(&mut session, "ui.copy_page_latex", &[]), json!({"action":"copy", "format":"latex"}));
            assert!(session.run("ui.copy_page_latex", &p(&[("path", "unused")])).is_err());
            assert_eq!(json_run(&mut session, "ui.align_equation", &[])["action"], "align");
            assert_eq!(json_run(&mut session, "ui.proof_fold", &[("block", "2")])["block"], 2);
            assert!(session.run("ui.proof_fold", &p(&[("block", "-1")])).is_err());
            assert_eq!(file_tree(temp.path()), before);
        }
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn google_drive_commands_sync_without_a_token_and_disconnect_safely() {
        let tmp = TempDir::new("drive-commands");
        let mut s = session(&tmp);
        std::fs::create_dir_all(s.root().join("physics")).expect("notebook");
        std::fs::write(s.root().join("physics/example.md"), "hello").expect("note");
        let doc = tmp.path().join("private-name.zip");
        crate::sync::DriveFile::create(&doc, s.root()).expect("document");
        let args = p(&[("provider", "google_drive"), ("sync_file", doc.to_str().expect("path")), ("auto_sync", "true")]);
        s.run("sync.configure", &args).expect("connect");
        let status = sync_status_json(&s).expect("status");
        assert_eq!(status["provider"], "google_drive");
        assert_eq!(status["auto_sync"], true);
        assert!(!status.to_string().contains("private-name"));
        assert!(!crate::sync::SyncConfig::load(&s.settings).auto_sync);
        assert!(crate::sync::SyncProvider::active_config(&s.settings).auto_sync);
        let before = std::fs::read(&doc).expect("before");
        s.run("sync.now", &Params::new()).expect("sync");
        let after = std::fs::read(&doc).expect("after");
        assert_ne!(before, after);
        let unrelated = tmp.path().join("unrelated.zip");
        std::fs::write(&unrelated, b"unrelated").expect("unrelated file");
        let bad = p(&[("provider", "google_drive"), ("sync_file", unrelated.to_str().expect("path"))]);
        assert!(s.run("sync.configure", &bad).is_err());
        s.run("sync.now", &Params::new()).expect("original connection retained");
        let other_root = tmp.path().join("other");
        std::fs::create_dir_all(&other_root).expect("other root");
        let mut other = Session::new(&other_root, s.settings.clone()).expect("other session");
        assert!(other.run("sync.now", &Params::new()).is_err());
        assert!(!other_root.join("physics/example.md").exists());
        assert!(s.run("sync.configure", &p(&[("provider", "other")])).is_err());
        assert_eq!(sync_status_json(&s).expect("status")["provider"], "google_drive");
        s.run("sync.configure", &p(&[("provider", "off")])).expect("disconnect");
        assert_eq!(sync_status_json(&s).expect("status")["provider"], "off");
        assert!(s.run("sync.now", &Params::new()).is_err());
        assert_eq!(std::fs::read(&doc).expect("remote"), after);
        assert_eq!(std::fs::read_to_string(s.root().join("physics/example.md")).expect("local"), "hello");
        s.run("sync.configure", &p(&[("provider", "kdrive")])).expect("switch");
        assert_eq!(sync_status_json(&s).expect("status")["provider"], "kdrive");
    }

    fn text_of(out: Output) -> String {
        match out {
            Output::Text(t) => t,
            other => panic!("expected text, got {other:?}"),
        }
    }

    fn path_of(out: Output) -> PathBuf {
        match out {
            Output::Path(p) => p,
            other => panic!("expected a path, got {other:?}"),
        }
    }

    #[test]
    fn blank_handwriting_pages_omit_the_printed_date_in_both_formats() {
        let temp = TempDir::new("blank-canvas");
        let mut s = session(&temp);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook");
        for format in ["html", "cmgfm"] {
            let args = p(&[("parent", "work/new-section-1"), ("kind", "page"), ("blank", "true"), ("format", format)]);
            let Output::Path(path) = s.run("node.create", &args).expect("handwrite") else {
                panic!("expected a new page");
            };
            let page = page::load_page(&path).expect("load");
            assert!(page.body.trim().is_empty(), "{format}: {}", page.body);
            assert!(!page.has_title);
            assert!(page::versions(&path).expect("versions").is_empty());
        }
    }

    #[test]
    fn writing_preferences_are_independent_persisted_and_validated_together() {
        let temp = TempDir::new("writing-options");
        let mut s = session(&temp);
        s.run("ui.toolbar_dock", &p(&[("edge", "bottom")])).expect("dock");
        s.run("ui.writing_options", &p(&[("left_handed", "true"), ("auto_hide", "true")])).expect("writing");
        s.run("ui.writing_options", &p(&[("tap_gestures", "true"), ("swipe_recents", "true")])).expect("gestures");
        assert!(s.run("ui.writing_options", &p(&[("auto_hide", "false"), ("tap_gestures", "nope")])).is_err());
        let reload = session(&temp);
        let options = reload.studio_options();
        assert_eq!(options, s.studio_options());
        assert!(options.auto_hide && options.left_handed && options.swipe_recents && options.tap_gestures);
        assert!(reload.has_docked_tools());
    }

    #[test]
    fn page_background_accepts_exact_rgb_and_preserves_rules_across_reopens() {
        let temp = TempDir::new("paper-rgb");
        let mut s = session(&temp);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("create");
        let page = "work/new-section-1/untitled-page";
        let get = p(&[("path", page)]);
        let set = p(&[("path", page), ("paper", "dots"), ("color", "#02F0AB"), ("rules", "gray")]);
        s.run("page.paper", &set).expect("paper");
        let mut s = session(&temp);
        for bad in ["#bad", "#7777777", "#FFG000"] {
            assert!(s.run("page.paper", &p(&[("path", page), ("color", bad), ("rules", "blue")])).is_err());
        }
        assert!(s.run("page.paper", &p(&[("path", page), ("color", "#AABBCC"), ("rules", "invalid")])).is_err());
        assert_eq!(text_of(s.run("page.paper", &get).expect("loaded")), "dots #02F0AB gray");
        assert_eq!(text_of(s.run("page.paper", &p(&[("path", page), ("color", "none")])).expect("reset")), "dots none gray");
    }

    #[test]
    fn pencil_placement_clears_legacy_edges_atomically_and_preserves_other_options() {
        use crate::folio::{Corner, DockEdge, FolioOptions};
        let temp = TempDir::new("pencil-placement-profiles");
        let mut s = session(&temp);
        let mut folio = FolioOptions::default();
        folio.layouts[0].pens = Some(DockEdge::Left);
        folio.layouts[1].pens = Some(DockEdge::Right);
        folio.layouts[2].pens = Some(DockEdge::Top);
        folio.layouts[1].header = Some(Corner::BottomLeft);
        s.run("ui.folio", &folio.params()).expect("legacy layout");
        s.settings.set("left_handed", "true").expect("handedness");
        s.settings.set("tablet_tools_minimized", "false").expect("expanded");
        s.run("ui.toolbar_dock", &p(&[("edge", "floating")])).expect("floating");
        assert!(!s.has_docked_tools());
        let loaded = FolioOptions::load(&s.settings);
        assert!(loaded.layouts.iter().all(|layout| layout.pens.is_none()));
        assert_eq!(loaded.layouts[1].header, Some(Corner::BottomLeft));
        let reopened = session(&temp);
        assert!(!reopened.has_docked_tools());
        assert!(reopened.studio_options().left_handed);
        assert_eq!(reopened.settings.get("tablet_tools_minimized").as_deref(), Some("false"));
        s.run("ui.toolbar_dock", &p(&[("edge", "left")])).expect("dock");
        let reopened = session(&temp);
        assert!(reopened.has_docked_tools());
        assert_eq!(reopened.studio_options().toolbar_dock, crate::ToolbarDock::Left);
    }

    #[test]
    fn pencil_placement_write_failure_keeps_live_state_unchanged() {
        let temp = TempDir::new("pencil-placement-write-failure");
        let settings_path = temp.path().join("unwritable-settings");
        std::fs::create_dir(&settings_path).expect("directory in place of settings file");
        let mut s = Session::new(&temp.path().join("notebooks"), Settings::at(settings_path)).expect("session");
        assert!(s.run("ui.toolbar_dock", &p(&[("edge", "left")])).is_err());
        assert!(!s.has_docked_tools());
    }

    #[test]
    fn canvas_layout_and_tablet_tool_commands_validate_and_persist() {
        let temp = TempDir::new("canvas-layout-command");
        let mut s = session(&temp);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook");
        s.run("view.zoom_lock", &p(&[])).expect("lock zoom gestures");
        assert_eq!(s.settings.get("zoom_locked").as_deref(), Some("true"));
        assert!(s.run("view.zoom_lock", &p(&[("enabled", "sometimes")])).is_err());
        s.run("view.zoom_lock", &p(&[("enabled", "false")])).expect("unlock");
        assert_eq!(s.settings.get("zoom_locked").as_deref(), Some("false"));
        s.run("ui.toolbar_dock", &p(&[("edge", "right")])).expect("dock");
        assert!(s.has_docked_tools());
        s.run("ui.toolbar_dock", &p(&[("edge", "floating")])).expect("float");
        assert!(!s.has_docked_tools());
        assert!(!session(&temp).has_docked_tools());
        let page = "work/new-section-1/untitled-page";
        let get = || p(&[("path", page)]);
        assert_eq!(text_of(s.run("page.canvas_layout", &get()).expect("default layout")), "infinite");
        for layout in page::CanvasLayout::ALL {
            let set = p(&[("path", page), ("layout", layout.id())]);
            assert_eq!(text_of(s.run("page.canvas_layout", &set).expect("set layout")), layout.id());
            assert_eq!(text_of(s.run("page.canvas_layout", &get()).expect("saved layout")), layout.id());
        }
        let set = p(&[("path", page), ("layout", "landscape")]);
        assert_eq!(text_of(s.run("page.canvas_layout", &set).expect("set orientation")), "landscape");
        assert!(s.run("page.canvas_layout", &p(&[("path", page), ("layout", "other")])).is_err());
        assert_eq!(text_of(s.run("page.canvas_layout", &get()).expect("saved layout")), "landscape");
        s.run("view.tablet_tools", &p(&[("minimized", "true")])).expect("minimize");
        assert_eq!(s.settings.get("tablet_tools_minimized").as_deref(), Some("true"));
        assert!(s.run("view.tablet_tools", &p(&[("minimized", "other")])).is_err());
        assert_eq!(s.settings.get("tablet_tools_minimized").as_deref(), Some("true"));
    }

    #[test]
    fn minimap_command_validates_and_persists_each_mode() {
        let temp = TempDir::new("minimap-command");
        let mut s = session(&temp);
        for (mode, show, collapsed) in
            [("collapsed", "true", "true"), ("expanded", "true", "false"), ("collapsed", "true", "true"), ("hidden", "false", "false")]
        {
            let result = s.run("view.minimap", &p(&[("mode", mode)])).expect("set minimap mode");
            let Output::Json(result) = result else {
                panic!("expected minimap mode JSON");
            };
            assert_eq!(result, serde_json::json!({ "mode": mode }));
            let saved = session(&temp).settings;
            assert_eq!(saved.get("show_minimap").as_deref(), Some(show));
            assert_eq!(saved.get("minimap_collapsed").as_deref(), Some(collapsed));
        }

        let before = std::fs::read(s.settings.path()).expect("saved minimap mode");
        assert!(matches!(s.run("view.minimap", &p(&[("mode", "other")])), Err(EngineError::BadParam(_))));
        assert!(matches!(s.run("view.minimap", &Params::new()), Err(EngineError::MissingParam("mode"))));
        assert_eq!(std::fs::read(s.settings.path()).expect("retained minimap mode"), before);
    }

    #[test]
    fn ids_are_unique_and_documented() {
        let mut seen = std::collections::HashSet::new();
        for c in registry() {
            assert!(seen.insert(c.id), "duplicate id {}", c.id);
            assert!(!c.label.is_empty());
            assert!(c.id.contains('.'), "ids are namespaced: {}", c.id);
        }
    }

    #[test]
    fn notebook_installation_is_not_an_app_command() {
        assert!(!registry().iter().any(|command| command.id == "notebook.welcome"));
    }

    /// OneNote gives a new notebook one section and one empty page. Nocturne does the same,
    /// so the user can start typing instead of building a structure first.
    #[test]
    fn a_new_notebook_starts_with_one_section_and_one_page() {
        let t = TempDir::new("eng-first");
        let mut s = session(&t);
        let _nb = path_of(s.run("notebook.create", &p(&[("name", "Work")])).expect("nb"));
        let tree = s.tree();
        let section = tree.first().and_then(|n| n.children.first()).expect("a section");
        assert_eq!(section.info.title, FIRST_SECTION);
        assert_eq!(section.info.kind, nocturne_model::NodeKind::Section);
        let page = section.children.first().expect("a page");
        assert_eq!(page.info.title, tree::UNTITLED_PAGE);
        assert_eq!(page.info.kind, nocturne_model::NodeKind::Page);
        assert!(page.children.is_empty());
        assert_eq!(tree.first().map(nocturne_store::Node::count), Some(3), "the notebook, the section and the page");
        // The page is real: its title and the date it was started, like a new OneNote page.
        match s.run("page.load", &p(&[("path", page.path.to_str().expect("utf8"))])).expect("load") {
            Output::Page(pg) => {
                // No title key was ever written: `has_title` says so, and the fallback
                // display word is not mistaken for a real title.
                assert!(!pg.has_title, "a page nobody has named yet carries no title key");
                assert_eq!(pg.title, "Untitled page");
                assert!(!pg.body.contains("<h1>"), "the body does not say the title again: {}", pg.body);
                assert!(pg.body.contains("page-date"), "a new page carries its date: {}", pg.body);
            }
            other => panic!("{other:?}"),
        }
        // The page follows the notebook's format.
        let md = path_of(s.run("notebook.create", &p(&[("name", "Notes"), ("format", "cmgfm")])).expect("nb"));
        assert!(
            md.join(nocturne_model::names::slug(FIRST_SECTION)).join(nocturne_model::names::slug(tree::UNTITLED_PAGE)).join("index.md").is_file()
        );
        // `empty=true` is the way to skip it.
        let bare = path_of(s.run("notebook.create", &p(&[("name", "Bare"), ("empty", "true")])).expect("nb"));
        assert_eq!(std::fs::read_dir(&bare).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).count(), 0);
    }

    /// Issue #166: Find Tags lists the tagged lines of a page, a section or every notebook, and
    /// can keep only one tag or only the To Do items not yet ticked.
    #[test]
    fn find_tags_lists_tagged_lines_by_scope_and_filter() {
        let t = TempDir::new("engine-find-tags");
        let mut s = session(&t);
        let nb = path_of(s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook"));
        let section = nb.join("new-section-1");
        let first = section.join("untitled-page");
        let body = "<p>#important Book the room</p><ul><li>plain</li></ul>";
        s.run("page.save", &p(&[("path", &first.to_string_lossy()), ("body", body)])).expect("save");
        let md = path_of(
            s.run("node.create", &p(&[("parent", &section.to_string_lossy()), ("kind", "page"), ("title", "Minutes"), ("format", "cmgfm")]))
                .expect("page"),
        );
        s.run("page.save", &p(&[("path", &md.to_string_lossy()), ("body", "- [x] Write minutes\n- [ ] Fix the build\n\n#question Who owns it?\n")]))
            .expect("save");
        let found = |s: &mut Session, extra: &[(&str, &str)]| match s.run("tags.find", &p(extra)).expect("tags.find") {
            Output::Tagged(found) => found.into_iter().map(|t| (t.tag.id(), t.text, t.done)).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        let all = found(&mut s, &[]);
        assert_eq!(all.len(), 4, "{all:?}");
        assert_eq!(found(&mut s, &[("scope", &first.to_string_lossy()), ("page", "true")]), vec![("important", "Book the room".to_string(), None)]);
        assert_eq!(found(&mut s, &[("tag", "question")]), vec![("question", "Who owns it?".to_string(), None)]);
        assert_eq!(found(&mut s, &[("unchecked", "true")]), vec![("todo", "Fix the build".to_string(), Some(false))]);
        assert_eq!(found(&mut s, &[("limit", "1")]).len(), 1);
        assert!(s.run("tags.find", &p(&[("tag", "nonsense")])).is_err());
        assert!(s.run("tags.find", &p(&[("unchecked", "maybe")])).is_err());
        assert!(s.run("tags.find", &p(&[("limit", "many")])).is_err());
        let json = crate::json::output_json(&s.run("tags.find", &p(&[("tag", "todo")])).expect("json"));
        assert_eq!(json[0]["label"], "To Do");
        assert_eq!(json[0]["done"], true);
        assert_eq!(json[0]["page"], "Minutes");
        assert_eq!(json[0]["block"], 0);
    }

    /// Issue #127: Search all pages finds pages in a notebook opened from another folder, once
    /// each, with the limit applied to every notebook together.
    #[test]
    fn search_finds_pages_in_a_notebook_opened_from_elsewhere() {
        let t = TempDir::new("engine-search-elsewhere");
        let settings = Settings::at(t.path().join("settings").join("s.toml"));
        let mut s = Session::new(&t.path().join("notebooks"), settings.clone()).expect("session");
        let here = path_of(s.run("notebook.create", &p(&[("name", "Here")])).expect("notebook"));
        let here_page = here.join("new-section-1").join("untitled-page");
        s.run("page.save", &p(&[("path", &here_page.to_string_lossy()), ("body", "<p>shared_token here</p>")])).expect("save");

        let away = t.path().join("away");
        std::fs::create_dir_all(&away).expect("dir");
        let mut other = Session::new(&away, settings.clone()).expect("other session");
        let made = path_of(other.run("notebook.create", &p(&[("name", "Elsewhere")])).expect("notebook"));
        let away_page = made.join("new-section-1").join("untitled-page");
        other
            .run("page.save", &p(&[("path", &away_page.to_string_lossy()), ("body", "<p>external_unique_token and shared_token</p>")]))
            .expect("save");
        s.run("notebook.open", &p(&[("path", &made.to_string_lossy())])).expect("open");

        let hits = |s: &mut Session, q: &str, limit: &str| match s.run("search.query", &p(&[("q", q), ("limit", limit)])).expect("search") {
            Output::Hits(h) => h,
            other => panic!("{other:?}"),
        };
        let found = hits(&mut s, "external_unique_token", "10");
        assert_eq!(found.len(), 1, "the page in the notebook opened from elsewhere is found: {found:?}");
        assert_eq!(hits(&mut s, "shared_token", "10").len(), 2, "a page in each notebook, each once");
        assert_eq!(hits(&mut s, "shared_token", "1").len(), 1, "the limit is for all the notebooks together");
    }

    #[test]
    fn a_notebook_from_elsewhere_opens_beside_the_others_and_stays_open() {
        let t = TempDir::new("engine-open-elsewhere");
        let settings = Settings::at(t.path().join("settings").join("s.toml"));
        let mut s = Session::new(&t.path().join("notebooks"), settings.clone()).expect("session");
        s.run("notebook.create", &p(&[("name", "Here")])).expect("notebook");

        // A notebook in a folder of its own, nowhere near the notebooks folder.
        let away = t.path().join("away");
        std::fs::create_dir_all(&away).expect("dir");
        let mut other = Session::new(&away, settings.clone()).expect("other session");
        let made = path_of(other.run("notebook.create", &p(&[("name", "Elsewhere")])).expect("notebook"));

        s.run("notebook.open", &p(&[("path", &made.to_string_lossy())])).expect("open");
        let titles: Vec<String> = s.tree().iter().map(|n| n.info.title.clone()).collect();
        assert_eq!(titles, vec!["Here".to_string(), "Elsewhere".to_string()], "both, the opened one last");
        // Its pages can be reached, which means paths inside it resolve.
        // Built with `join`, not with slashes: a Windows verbatim path (`\?\C:\...`) does
        // not accept forward slashes, and the canonical paths here are verbatim.
        let page = made.join("new-section-1").join("untitled-page");
        let loaded = s.run("page.load", &p(&[("path", &page.to_string_lossy())]));
        assert!(loaded.is_ok(), "a page inside the opened notebook: {loaded:?}");

        // It is remembered: a new session on the same settings has it too.
        let again = Session::new(&t.path().join("notebooks"), settings.clone()).expect("again");
        assert_eq!(again.tree().len(), 2, "still open next time");
        assert_eq!(again.opened_elsewhere().len(), 1);

        // Closing puts it away without touching the folder.
        s.run("notebook.close", &p(&[("path", &made.to_string_lossy())])).expect("close");
        assert_eq!(s.tree().len(), 1, "back to the one in the notebooks folder");
        assert!(made.is_dir(), "the folder is still there");
        // What is not a notebook is refused, and so is nothing at all.
        assert!(s.run("notebook.open", &p(&[("path", &t.path().join("away").to_string_lossy())])).is_err());
        assert!(s.run("notebook.open", &p(&[("path", "no/such/folder")])).is_err());
    }

    #[test]
    fn open_page_finds_the_page_for_a_notebook_a_section_or_a_page() {
        let t = TempDir::new("engine-open-page");
        let settings = Settings::at(t.path().join("settings").join("s.toml"));
        let root = t.path().join("notebooks");
        let mut s = Session::new(&root, settings.clone()).expect("session");
        let here = path_of(s.run("notebook.create", &p(&[("name", "Here")])).expect("notebook"));
        let section = here.join("new-section-1");
        let page = section.join("untitled-page");
        let open = |s: &mut Session, path: &str| s.run("open.page", &p(&[("path", path)])).map(path_of);

        // A notebook and a section give their first page; a page is itself. Relative or full.
        assert_eq!(open(&mut s, "here").expect("notebook"), page);
        assert_eq!(open(&mut s, "here/new-section-1").expect("section"), page);
        assert_eq!(open(&mut s, &section.to_string_lossy()).expect("full section path"), page);
        assert_eq!(open(&mut s, &page.to_string_lossy()).expect("page"), page);

        // A notebook that was put away is opened again.
        s.run("notebook.close", &p(&[("path", &here.to_string_lossy())])).expect("close");
        assert!(s.tree().is_empty());
        assert_eq!(open(&mut s, "here").expect("closed notebook"), page);
        assert_eq!(s.tree().len(), 1, "opened again");

        // A notebook kept somewhere else is opened beside the others, even from one of its pages.
        let away = t.path().join("away");
        let made = path_of(Session::new(&away, settings.clone()).expect("other").run("notebook.create", &p(&[("name", "Elsewhere")])).expect("nb"));
        let away_page = made.join("new-section-1").join("untitled-page");
        assert_eq!(open(&mut s, &away_page.to_string_lossy()).expect("page elsewhere"), away_page);
        assert_eq!(s.opened_elsewhere(), std::slice::from_ref(&made));
        assert_eq!(s.tree().len(), 2);

        // Nothing to show is an error, not an empty window.
        let bare = path_of(s.run("notebook.create", &p(&[("name", "Bare"), ("empty", "true")])).expect("bare"));
        let e = open(&mut s, &bare.to_string_lossy()).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(e.contains("no page"), "{e}");
        assert!(open(&mut s, "no/such/page").is_err());
        // A folder that is not part of any notebook is refused rather than turned into one.
        std::fs::create_dir_all(t.path().join("loose")).expect("dir");
        assert!(open(&mut s, &t.path().join("loose").to_string_lossy()).is_err());
        assert!(!t.path().join("loose").join("_node.toml").exists());
    }

    #[test]
    fn a_notebook_in_the_notebooks_folder_can_be_closed_and_reopened() {
        let t = TempDir::new("engine-close-root-notebook");
        let settings = Settings::at(t.path().join("settings").join("s.toml"));
        let mut s = Session::new(&t.path().join("notebooks"), settings.clone()).expect("session");
        let made = path_of(s.run("notebook.create", &p(&[("name", "Testing")])).expect("notebook"));
        let metadata = made.join("_node.toml");
        let original = std::fs::read(&metadata).expect("notebook metadata exists");

        assert!(
            matches!(s.run("notebook.close", &p(&[("path", &made.to_string_lossy())])).expect("close"), Output::Text(result) if result == "closed")
        );
        assert!(s.tree().is_empty(), "the notebook is put away from the tree");
        assert_eq!(std::fs::read(&metadata).expect("notebook remains on disk"), original, "its files are untouched");

        let mut again = Session::new(&t.path().join("notebooks"), settings).expect("reopen session");
        assert!(again.tree().is_empty(), "the closed notebook stays put away after restart");
        again.run("notebook.open", &p(&[("path", &made.to_string_lossy())])).expect("reopen notebook");
        assert_eq!(again.tree().first().map(|n| n.info.title.as_str()), Some("Testing"));
    }

    #[test]
    fn opening_an_empty_folder_initializes_a_notebook_but_leaves_other_folders_alone() {
        let t = TempDir::new("engine-open-empty-folder");
        let mut s = session(&t);
        let empty = t.path().join("Testing");
        std::fs::create_dir(&empty).expect("empty folder");

        let opened = path_of(s.run("notebook.open", &p(&[("path", &empty.to_string_lossy())])).expect("open empty folder"));
        assert_eq!(opened, empty.canonicalize().expect("canonical path"));
        assert_eq!(s.tree().first().map(|n| n.info.title.as_str()), Some("Testing"));
        assert!(opened.join("_node.toml").is_file(), "the chosen folder is now a notebook");
        assert_eq!(std::fs::read_dir(&opened).expect("read notebook").count(), 1, "it remains empty apart from notebook metadata");

        let ordinary = t.path().join("Ordinary");
        std::fs::create_dir(&ordinary).expect("ordinary folder");
        let keep = ordinary.join("keep.txt");
        std::fs::write(&keep, "leave this file alone").expect("write user file");
        assert!(s.run("notebook.open", &p(&[("path", &ordinary.to_string_lossy())])).is_err());
        assert_eq!(std::fs::read_to_string(&keep).expect("preserved file"), "leave this file alone");
        assert!(!ordinary.join("_node.toml").exists(), "an ordinary nonempty folder stays untouched");
    }

    /// SUP-002: pages that sit next to each other in their numbers can be renumbered ten apart,
    /// which makes room for a page between them.
    #[test]
    fn renumbering_a_section_makes_room_between_adjacent_pages() {
        let t = TempDir::new("engine-renumber");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook");
        let section = "work/new-section-1";
        for (title, order) in [("First", "11"), ("Second", "12")] {
            s.run("node.create", &p(&[("parent", section), ("kind", "page"), ("title", title), ("order", order)])).expect("page");
        }
        s.run("node.renumber", &p(&[("path", section)])).expect("renumber the section");
        s.run("node.create", &p(&[("parent", section), ("kind", "page"), ("title", "Middle"), ("order", "25")])).expect("between");
        let tree = text_of(s.run("tree.read", &p(&[("path", section)])).expect("tree"));
        let titles: Vec<&str> = tree.lines().filter_map(|l| l.trim().split("  [").next()).skip(1).collect();
        assert_eq!(titles, vec!["Untitled page", "First", "Middle", "Second"], "the page lands between its neighbours:\n{tree}");
    }

    #[test]
    fn a_page_can_be_slipped_between_two_others() {
        let t = TempDir::new("engine-order");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook");
        let section = "work/new-section-1";
        for title in ["First", "Second"] {
            s.run("node.create", &p(&[("parent", section), ("kind", "page"), ("title", title)])).expect("page");
        }
        // The section already has the page a new notebook starts with, so the three pages
        // are numbered 10, 20 and 30: 25 slips one between the second and the third.
        s.run("node.create", &p(&[("parent", section), ("kind", "page"), ("title", "Middle"), ("order", "25")])).expect("between");
        let tree = text_of(s.run("tree.read", &p(&[("path", section)])).expect("tree"));
        let titles: Vec<&str> = tree.lines().filter_map(|l| l.trim().split("  [").next()).skip(1).collect();
        assert_eq!(
            titles,
            vec!["Untitled page", "First", "Middle", "Second"],
            "the new page sits where it was asked for:
{tree}"
        );
        assert!(s.run("node.create", &p(&[("parent", section), ("kind", "page"), ("title", "Bad"), ("order", "soon")])).is_err());
    }

    /// `node.create` for a page with no `title` at all, or a blank one, is the "Add Page"
    /// case: it must not be confused with a real title that happens to say "Untitled page".
    #[test]
    fn a_page_added_with_no_title_is_untitled() {
        let t = TempDir::new("engine-untitled");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work"), ("empty", "true"), ("format", "cmgfm")])).expect("notebook");
        let sec = path_of(s.run("node.create", &p(&[("parent", "work"), ("kind", "section"), ("title", "Notes")])).expect("section"));
        let sec = sec.to_str().expect("utf8");
        let page = path_of(s.run("node.create", &p(&[("parent", sec), ("kind", "page"), ("order", "40")])).expect("page"));
        match s.run("page.load", &p(&[("path", page.to_str().expect("utf8"))])).expect("load") {
            Output::Page(pg) => {
                assert!(!pg.has_title, "nothing was typed for it, so it carries no title key");
                assert_eq!(pg.title, "Untitled page");
            }
            other => panic!("{other:?}"),
        }
        let info = nocturne_store::tree::read_node(&page).expect("node info");
        assert_eq!(info.title, "Untitled page", "the tree shows the same fallback");
        assert_eq!(info.order, 40, "an untitled page still takes the order it was asked for");
        let text = std::fs::read_to_string(page.join("index.md")).expect("page file");
        assert!(!text.contains("title:"), "no title key was written at all:\n{text}");

        // A blank title is the same as no title at all.
        let blank = path_of(s.run("node.create", &p(&[("parent", sec), ("kind", "page"), ("title", "   ")])).expect("page"));
        match s.run("page.load", &p(&[("path", blank.to_str().expect("utf8"))])).expect("load") {
            Output::Page(pg) => assert!(!pg.has_title, "a blank title is treated as none"),
            other => panic!("{other:?}"),
        }

        // A section or section group still needs a real title.
        assert!(matches!(s.run("node.create", &p(&[("parent", "work"), ("kind", "section")])), Err(EngineError::MissingParam("title"))));

        // The page stops being untitled the moment it is given a real title, the same way
        // typing a name into the title area would.
        s.run("node.title", &p(&[("path", page.to_str().expect("utf8")), ("title", "Shopping List")])).expect("rename");
        match s.run("page.load", &p(&[("path", page.to_str().expect("utf8"))])).expect("load") {
            Output::Page(pg) => {
                assert!(pg.has_title, "a title was just given to it");
                assert_eq!(pg.title, "Shopping List");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_page_remembers_how_its_boxes_are_arranged() {
        let t = TempDir::new("engine-boxes");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work"), ("format", "cmgfm")])).expect("notebook");
        let path = "work/new-section-1/untitled-page";
        let page = p(&[("path", path)]);
        let save = |s: &mut Session, body: &str| {
            s.run("page.save", &p(&[("path", path), ("body", body)])).expect("save");
        };
        save(&mut s, "one\n\ntwo\n\nthree\n");
        assert_eq!(text_of(s.run("page.containers", &page).expect("read")), "", "a page nobody arranged is one column");

        let set = p(&[("path", path), ("boxes", "0,0,420,2; 460,24,300,1")]);
        assert_eq!(text_of(s.run("page.containers", &set).expect("set")), "0,0,420,2; 460,24,300,1");
        assert_eq!(text_of(s.run("page.containers", &page).expect("read")), "0,0,420,2; 460,24,300,1");

        // The boxes are elements in the page's own text, so what the window shows is what the
        // file says, and the file opens as boxes anywhere that reads it.
        let file = s.resolve(path).expect("path").join("index.md");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        assert_eq!(text.matches("class=\"nc-box\"").count(), 2, "one element per box:\n{text}");
        assert!(text.contains("data-x=\"460\" data-y=\"24\" data-width=\"300\""), "with its place:\n{text}");
        assert!(!text.contains("containers:"), "and not on a line in the front matter:\n{text}");

        // A body written with the boxes in it keeps them. A plain body is one column.
        let body = match s.run("page.load", &page).expect("load") {
            Output::Page(p) => p.body,
            other => panic!("not a page: {other:?}"),
        };
        assert!(body.contains("nc-box"), "the page's body carries them:\n{body}");
        save(&mut s, &body);
        assert_eq!(text_of(s.run("page.containers", &page).expect("read")), "0,0,420,2; 460,24,300,1", "saving the body as it is keeps them");
        save(&mut s, "one\n\ntwo\n\nthree\n");
        assert_eq!(text_of(s.run("page.containers", &page).expect("read")), "", "a plain body is one column");

        // Counts that do not match the blocks are refused, and so is a box line that is not one.
        assert!(s.run("page.containers", &p(&[("path", path), ("boxes", "0,0,420,5")])).is_err());
        assert!(s.run("page.containers", &p(&[("path", path), ("boxes", "sideways")])).is_err());

        // An empty list puts an arranged page back in one column.
        s.run("page.containers", &set).expect("set again");
        assert_eq!(text_of(s.run("page.containers", &p(&[("path", path), ("boxes", "")])).expect("clear")), "");
        assert!(!std::fs::read_to_string(&file).unwrap_or_default().contains("nc-box"));
    }

    #[test]
    fn a_page_can_be_told_which_way_it_reads() {
        let t = TempDir::new("engine-dir");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work"), ("format", "cmgfm")])).expect("notebook");
        let page = p(&[("path", "work/new-section-1/untitled-page")]);
        assert_eq!(text_of(s.run("page.direction", &page).expect("read")), "auto", "nobody has said yet");

        let set = p(&[("path", "work/new-section-1/untitled-page"), ("dir", "rtl")]);
        s.run("page.direction", &set).expect("set");
        assert_eq!(text_of(s.run("page.direction", &page).expect("read")), "rtl");
        // It is in the file, so it travels with the folder.
        let file = s.resolve("work/new-section-1/untitled-page").expect("path").join("index.md");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(text.contains("dir: rtl"), "{text}");

        // Saving the page keeps it, and auto takes it out again.
        s.run("page.save", &p(&[("path", "work/new-section-1/untitled-page"), ("body", "مرحبا")])).expect("save");
        assert_eq!(text_of(s.run("page.direction", &page).expect("read")), "rtl", "a save must not lose it");
        s.run("page.direction", &p(&[("path", "work/new-section-1/untitled-page"), ("dir", "auto")])).expect("auto");
        assert_eq!(text_of(s.run("page.direction", &page).expect("read")), "auto");
        assert!(s.run("page.direction", &p(&[("path", "work/new-section-1/untitled-page"), ("dir", "sideways")])).is_err());
    }

    /// Justification is told to the page by the paragraph's place among its blocks, and the
    /// page's words are not touched by it.
    #[test]
    fn a_page_can_be_told_which_paragraphs_are_justified() {
        let t = TempDir::new("engine-justify");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work"), ("format", "cmgfm")])).expect("notebook");
        let path = "work/new-section-1/untitled-page";
        let page = p(&[("path", path)]);
        assert_eq!(text_of(s.run("page.justify", &page).expect("read")), "", "nothing is justified until it is asked for");

        let body = "واحد\n\nاثنان\n\nثلاثة\n";
        s.run("page.save", &p(&[("path", path), ("body", body)])).expect("save");
        s.run("page.justify", &p(&[("path", path), ("blocks", "1")])).expect("set");
        assert_eq!(text_of(s.run("page.justify", &page).expect("read")), "1");

        // A strength rides with the block number, and a number on its own is the middle one.
        s.run("page.justify", &p(&[("path", path), ("blocks", "1:high, 2")])).expect("set");
        assert_eq!(text_of(s.run("page.justify", &page).expect("read")), "1:high, 2");
        s.run("page.justify", &p(&[("path", path), ("blocks", "1")])).expect("set");

        // It is in the file, so it travels with the folder, and the words are as they were.
        let file = s.resolve(path).expect("path").join("index.md");
        assert!(std::fs::read_to_string(&file).expect("read").contains("justify: 1"));
        match s.run("page.load", &page).expect("load") {
            Output::Page(loaded) => assert_eq!(loaded.body.trim_end(), body.trim_end(), "no tatweel is written into the page"),
            other => panic!("expected a page, got {other:?}"),
        }

        // Saving the page keeps it; an empty list draws every paragraph ragged again.
        s.run("page.save", &p(&[("path", path), ("body", body)])).expect("save");
        assert_eq!(text_of(s.run("page.justify", &page).expect("read")), "1", "a save must not lose it");
        assert_eq!(text_of(s.run("page.justify", &p(&[("path", path), ("blocks", "")])).expect("clear")), "");
        assert!(s.run("page.justify", &p(&[("path", path), ("blocks", "sideways")])).is_err());
    }

    /// An HTML page keeps it too, in a meta tag.
    #[test]
    fn an_html_page_keeps_its_direction_in_a_meta_tag() {
        let t = TempDir::new("engine-dir-html");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work"), ("format", "html")])).expect("notebook");
        let path = "work/new-section-1/untitled-page";
        s.run("page.direction", &p(&[("path", path), ("dir", "rtl")])).expect("set");
        s.run("page.save", &p(&[("path", path), ("body", "<p>مرحبا</p>")])).expect("save");
        assert_eq!(text_of(s.run("page.direction", &p(&[("path", path)])).expect("read")), "rtl");
        let loaded = s.run("page.load", &p(&[("path", path)])).expect("load");
        match loaded {
            Output::Page(page) => assert_eq!(page.dir, Some(Dir::Rtl)),
            other => panic!("expected a page, got {other:?}"),
        }
    }

    #[test]
    fn full_workflow_through_commands_only() {
        let t = TempDir::new("eng1");
        let mut s = session(&t);
        let nb = path_of(s.run("notebook.create", &p(&[("name", "Work"), ("empty", "true")])).expect("nb"));
        let sec = path_of(
            s.run("node.create", &p(&[("parent", nb.to_str().expect("utf8")), ("kind", "section"), ("title", "Projects"), ("format", "cmgfm")]))
                .expect("sec"),
        );
        let page = path_of(s.run("node.create", &p(&[("parent", sec.to_str().expect("utf8")), ("kind", "page"), ("title", "Plan")])).expect("page"));
        assert!(page.join("index.md").is_file(), "the section's format applies");
        let sub = path_of(
            s.run("node.create", &p(&[("parent", page.to_str().expect("utf8")), ("kind", "page"), ("title", "Sub"), ("format", "html")]))
                .expect("sub"),
        );
        assert!(sub.join("index.html").is_file(), "an explicit format wins");
        assert_eq!(s.tree().len(), 1);
        assert_eq!(s.tree()[0].count(), 4);
        s.run("page.save", &p(&[("path", page.to_str().expect("utf8")), ("body", "# Plan\n\nship it\n")])).expect("save");
        match s.run("page.load", &p(&[("path", page.to_str().expect("utf8"))])).expect("load") {
            Output::Page(pg) => assert_eq!(pg.body, "# Plan\n\nship it\n"),
            other => panic!("{other:?}"),
        }
        match s.run("search.query", &p(&[("q", "ship")])).expect("search") {
            Output::Hits(h) => assert_eq!(h.len(), 1),
            other => panic!("{other:?}"),
        }
        s.run("node.title", &p(&[("path", page.to_str().expect("utf8")), ("title", "Plan v2")])).expect("title");
        assert_eq!(s.tree()[0].children[0].children[0].info.title, "Plan v2");
        match s.run("node.delete", &p(&[("path", page.to_str().expect("utf8"))])).expect("delete") {
            Output::Count(n) => assert_eq!(n, 2),
            other => panic!("{other:?}"),
        }
        assert_eq!(s.tree()[0].count(), 2);
    }

    #[test]
    fn relative_paths_resolve_from_the_notebooks_folder() {
        let t = TempDir::new("eng2");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("nb");
        s.run("node.create", &p(&[("parent", "work"), ("kind", "page"), ("title", "P")])).expect("page by relative path");
    }

    #[test]
    fn notebook_trash_is_available_after_restart_with_an_empty_library() {
        let t = TempDir::new("eng-library-trash");
        let mut s = session(&t);
        let path = path_of(s.run("notebook.create", &p(&[("name", "Work")])).expect("create"));
        let original = s.tree().to_vec();
        let Output::Text(id) = s.run("notebook.trash", &p(&[("path", "work")])).expect("trash") else { panic!("receipt") };
        assert!(s.tree().is_empty());
        drop(s);
        let mut s = session(&t);
        let Output::Recycled(items) = s.run("notebook.trashed", &Params::new()).expect("list") else { panic!("items") };
        assert_eq!(items[0].id, id);
        let hidden = s.root().join(".nocturne-notebook-trash").join(&id).join("work");
        assert!(s.open_notebook(&hidden).is_err());
        assert!(s.resolve(&hidden.to_string_lossy()).is_err());
        assert_eq!(path_of(s.run("notebook.restore", &p(&[("id", &id)])).expect("restore")), path);
        assert_eq!(s.tree(), original);
        let Output::Text(id) = s.run("notebook.trash", &p(&[("path", &path.to_string_lossy())])).expect("trash") else { panic!("receipt") };
        s.run("notebook.purge", &p(&[("id", &id)])).expect("purge");
        assert!(s.run("notebook.restore", &p(&[("id", &id)])).is_err());
    }

    #[test]
    fn node_delete_can_return_the_exact_recycle_receipt() {
        let t = TempDir::new("eng-recycle-receipt");
        let mut s = session(&t);
        let Output::Path(notebook) = s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook") else { panic!("notebook path") };
        let Output::Path(page) =
            s.run("node.create", &p(&[("parent", "work/new-section-1"), ("kind", "page"), ("title", "Planning")])).expect("page")
        else {
            panic!("page path")
        };
        let Output::Text(receipt) = s.run("node.delete", &p(&[("path", &page.to_string_lossy()), ("receipt", "true")])).expect("delete") else {
            panic!("expected a receipt")
        };
        let entries = recycle::list(&notebook).expect("recycle bin");
        assert_eq!(entries.first().map(|item| item.id.as_str()), Some(receipt.as_str()));
        s.run("recycle.restore", &p(&[("notebook", &notebook.to_string_lossy()), ("id", &receipt)])).expect("restore");
        assert!(page.is_dir());
    }

    #[test]
    fn paths_outside_the_notebooks_folder_are_refused() {
        let t = TempDir::new("eng3");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("nb");
        std::fs::create_dir_all(t.path().join("elsewhere")).expect("dir");
        for bad in [t.path().to_str().expect("utf8"), "..", "../elsewhere", "work/../../elsewhere"] {
            assert!(s.run("node.delete", &p(&[("path", bad)])).is_err(), "{bad}");
            assert!(s.run("node.create", &p(&[("parent", bad), ("kind", "page"), ("title", "x")])).is_err(), "{bad}");
        }
        assert!(t.path().join("elsewhere").exists());
    }

    #[test]
    fn missing_and_bad_parameters_are_errors_not_panics() {
        let t = TempDir::new("eng4");
        let mut s = session(&t);
        assert!(matches!(s.run("notebook.create", &p(&[])), Err(EngineError::MissingParam("name"))));
        assert!(matches!(s.run("no.such.command", &p(&[])), Err(EngineError::UnknownCommand(_))));
        assert!(s.run("notebook.create", &p(&[("name", "x"), ("format", "docx")])).is_err());
        assert!(s.run("search.query", &p(&[("q", "x"), ("limit", "many")])).is_err());
        assert!(s.run("settings.default_format.set", &p(&[("format", "pdf")])).is_err());
    }

    #[test]
    fn settings_commands() {
        let t = TempDir::new("eng5");
        let mut s = session(&t);
        s.run("settings.default_format.set", &p(&[("format", "markdown")])).expect("set");
        match s.run("settings.default_format.get", &p(&[])).expect("get") {
            Output::Text(m) => assert!(m.starts_with("cmgfm"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn library_saved_searches_are_local_idempotent_and_bounded() {
        let t = TempDir::new("saved-searches");
        let mut s = session(&t);
        for query in ["  Méthodes   α ", "méthodes α"] {
            s.run("search.saved", &p(&[("q", query), ("enabled", "true")])).expect("save");
        }
        let mut reopened = session(&t);
        let listed = json_of(reopened.run("search.saved", &p(&[])).expect("list"));
        assert_eq!(listed["queries"], serde_json::json!(["Méthodes α"]));
        assert!(reopened.run("search.saved", &p(&[("q", "unapproved")])).is_err());
        for invalid in ["", "  ", "a\nb", &"x".repeat(161)] {
            assert!(reopened.run("search.saved", &p(&[("q", invalid), ("enabled", "true")])).is_err());
        }
        reopened.run("search.saved", &p(&[("q", "MÉTHODES α"), ("enabled", "false")])).expect("remove");
        assert!(session(&t).saved_searches().is_empty());
        for n in 0..Session::MAX_SAVED_SEARCHES {
            reopened.run("search.saved", &p(&[("q", &n.to_string()), ("enabled", "true")])).expect("save");
        }
        assert!(reopened.run("search.saved", &p(&[("q", "overflow"), ("enabled", "true")])).is_err());
        assert_eq!(session(&t).saved_searches().len(), Session::MAX_SAVED_SEARCHES);
    }

    #[test]
    fn page_favourite_batch_validates_all_pages_before_one_settings_write() {
        let t = TempDir::new("batch-favourites");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook");
        s.run("notebook.create", &p(&[("name", "Learn")])).expect("notebook");
        let one = "work/new-section-1/untitled-page";
        let two = "learn/new-section-1/untitled-page";
        let both = serde_json::json!([one, two, one]).to_string();
        let bad = serde_json::json!([one, "learn"]).to_string();
        assert!(s.run("page.favourite", &p(&[("paths", &bad), ("enabled", "true")])).is_err());
        assert!(s.run("page.favourite", &p(&[("paths", &both), ("enabled", "toggle")])).is_err());
        assert!(s.run("page.favourite", &p(&[("path", two), ("paths", &both), ("enabled", "true")])).is_err());
        assert!(session(&t).favourite_pages().is_empty());
        s.run("page.favourite", &p(&[("paths", &both), ("enabled", "true")])).expect("save favourites");
        let mut reopened = session(&t);
        assert_eq!(reopened.favourite_pages().len(), 2);
        reopened.run("page.favourite", &p(&[("paths", &both), ("enabled", "false")])).expect("remove");
        assert!(session(&t).favourite_pages().is_empty());
    }

    #[test]
    fn page_favourite_batch_rejects_replaced_pages_without_affecting_the_rest() {
        let t = TempDir::new("batch-favourites-replaced");
        let mut s = session(&t);
        let sample = crate::sample::create_sample(&mut s, None).expect("sample");
        let paths = serde_json::json!([sample.deep_page, sample.md_page]).to_string();
        let args = p(&[("paths", &paths), ("enabled", "true")]);
        std::fs::rename(&sample.md_page, t.path().join("previous")).expect("moved");
        std::fs::rename(&sample.html_page, &sample.md_page).expect("replaced");
        assert!(s.run("page.favourite", &args).is_err());
        assert!(s.favourite_pages().is_empty());
        assert!(session(&t).favourite_pages().is_empty());
        s.refresh();
        s.run("page.favourite", &args).expect("new selection after refresh");
        assert_eq!(session(&t).favourite_pages().len(), 2);
    }

    #[test]
    fn page_favourite_sets_and_toggles_a_page_across_reloads() {
        let t = TempDir::new("favourite-page-command");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook");
        let page = "work/new-section-1/untitled-page";
        assert!(s.run("page.favourite", &p(&[("path", "work")])).is_err(), "container");
        assert!(s.run("page.favourite", &p(&[("path", "..")])).is_err(), "outside root");
        assert!(s.run("page.favourite", &p(&[("path", page), ("enabled", "sometimes")])).is_err(), "invalid switch");
        assert!(s.favourite_pages().is_empty());
        for _ in 0..2 {
            let result = s.run("page.favourite", &p(&[("path", page), ("enabled", "true")])).expect("add favourite");
            assert_eq!(json_of(result)["favourite"], true);
        }
        let dir = s.resolve(page).expect("page path");
        let mut reopened = session(&t);
        assert_eq!(reopened.favourite_pages(), vec![(dir, "Untitled page".to_string())]);
        let result = reopened.run("page.favourite", &p(&[("path", page)])).expect("toggle favourite off");
        assert_eq!(json_of(result)["favourite"], false);
        assert!(session(&t).favourite_pages().is_empty());
    }

    #[test]
    fn page_favourite_keeps_legacy_pages_without_ids_through_a_move() {
        let t = TempDir::new("favourite-page-legacy");
        let mut s = session(&t);
        let nb = path_of(s.run("notebook.create", &p(&[("name", "Work"), ("empty", "true")])).expect("notebook"));
        let path = nb.join("legacy");
        std::fs::create_dir(&path).expect("legacy page directory");
        std::fs::write(path.join("index.md"), "---\ntitle: Legacy note\n---\n\nOriginal text\n").expect("legacy page");
        assert!(tree::read_node(&path).expect("legacy metadata").id.is_empty());
        s.refresh();
        s.run("page.favourite", &p(&[("path", "work/legacy")])).expect("favourite the legacy page");
        s.run("node.create", &p(&[("parent", "work"), ("kind", "section"), ("title", "Archive")])).expect("section");
        let moved = path_of(s.run("node.move", &p(&[("path", "work/legacy"), ("to", "work/archive")])).expect("move legacy page"));
        assert_eq!(s.favourite_pages(), vec![(moved.clone(), "Legacy note".into())]);
        assert_eq!(session(&t).favourite_pages(), vec![(moved, "Legacy note".into())]);
    }

    #[test]
    fn page_favourite_can_retry_after_a_settings_write_failure() {
        let t = TempDir::new("favourite-page-settings-failure");
        let mut s = session(&t);
        s.run("notebook.create", &p(&[("name", "Work")])).expect("notebook");
        let settings_path = s.settings.path().to_path_buf();
        std::fs::create_dir_all(&settings_path).expect("block settings write with a directory");
        let params = p(&[("path", "work/new-section-1/untitled-page"), ("enabled", "true")]);
        assert!(s.run("page.favourite", &params).is_err());
        assert!(s.favourite_pages().is_empty());
        std::fs::remove_dir(&settings_path).expect("restore writable settings path");
        s.run("page.favourite", &params).expect("retry");
        assert_eq!(session(&t).favourite_pages().len(), 1);
    }

    #[test]
    fn attaching_a_file_and_bytes() {
        let t = TempDir::new("eng6");
        let mut s = session(&t);
        let nb = path_of(s.run("notebook.create", &p(&[("name", "N")])).expect("nb"));
        let page = path_of(s.run("node.create", &p(&[("parent", nb.to_str().expect("utf8")), ("kind", "page"), ("title", "P")])).expect("page"));
        let src = t.path().join("clip.mp4");
        std::fs::write(&src, b"v").expect("src");
        match s.run("page.attach", &p(&[("path", page.to_str().expect("utf8")), ("source", src.to_str().expect("utf8"))])).expect("attach") {
            Output::Text(link) => assert_eq!(link, "assets/clip.mp4"),
            other => panic!("{other:?}"),
        }
        assert_eq!(s.attach_bytes(page.to_str().expect("utf8"), "pic.png", b"png").expect("bytes"), "assets/pic.png");
    }

    #[test]
    fn check_command_reports() {
        let t = TempDir::new("eng7");
        let mut s = session(&t);
        let nb = path_of(s.run("notebook.create", &p(&[("name", "N")])).expect("nb"));
        match s.run("notebook.check", &p(&[("path", nb.to_str().expect("utf8"))])).expect("check") {
            Output::Report(r) => assert!(r.problems.is_empty() && r.nodes == 3, "the notebook with its first section and page: {r:?}"),
            other => panic!("{other:?}"),
        }
    }

    /// Every command, with junk parameters, must return a result and never panic or
    /// touch anything outside the notebooks folder.
    #[test]
    fn hostile_params_never_panic() {
        let t = TempDir::new("eng8");
        let mut s = session(&t);
        let nb = path_of(s.run("notebook.create", &p(&[("name", "Work")])).expect("nb"));
        let outside = t.path().join("outside.txt");
        std::fs::write(&outside, "keep").expect("outside");
        let long = "x".repeat(10_000);
        let junk: Vec<String> = vec![
            String::new(),
            " ".into(),
            "\u{0}".into(),
            "..".into(),
            "../..".into(),
            "C:\\Windows".into(),
            "/etc".into(),
            "a/b/c".into(),
            "\u{1F600}\u{e9}\u{4e2d}".into(),
            "page".into(),
            "section".into(),
            "html".into(),
            "-1".into(),
            "99999999999999999999".into(),
            nb.to_string_lossy().into_owned(),
            outside.to_string_lossy().into_owned(),
            long,
        ];
        let keys = ["name", "parent", "kind", "title", "format", "path", "body", "source", "q", "limit", "mode", "enabled"];
        for spec in registry() {
            for value in &junk {
                let mut params = Params::new();
                for k in keys {
                    params.insert(k.to_string(), value.clone());
                }
                if spec.id == "node.delete" && value == &nb.to_string_lossy() {
                    continue; // a legitimate delete of the notebook; covered elsewhere
                }
                let r = s.run(spec.id, &params);
                assert!(!matches!(r, Err(EngineError::Panicked(_))), "{} panicked with {value:?}", spec.id);
            }
        }
        assert_eq!(std::fs::read_to_string(&outside).expect("outside"), "keep");
    }

    fn json_of(out: Output) -> serde_json::Value {
        match out {
            Output::Json(v) => v,
            other => panic!("expected json, got {other:?}"),
        }
    }

    #[test]
    fn ink_toggle_eraser_switches_and_restores_all_writing_tools_and_modes() {
        use crate::tool_state::{InkActiveMode, InkPenKind};

        let t = TempDir::new("eng-eraser-all");
        let mut s = session(&t);
        assert_eq!(s.ink_tool_state().active_mode, InkActiveMode::Write);
        assert_eq!(s.ink_tool_state().previous_writing_tool, InkPenKind::Pen);
        assert_eq!(s.ink_tool_state().rack_index, 0);

        for (rack_index, kind) in InkPenKind::ALL.into_iter().enumerate() {
            let rack_idx = rack_index + 1;
            s.select_writing_tool(kind, rack_idx);
            let to_erase = json_of(s.run("ink.toggle_eraser", &p(&[])).expect("toggle to eraser"));
            assert_eq!(to_erase["active_mode"], "erase");
            assert_eq!(to_erase["eraser"], true);
            assert_eq!(to_erase["writing_tool"], kind.id());
            assert_eq!(to_erase["rack_index"], rack_idx);
            assert_eq!(s.ink_tool_state().active_mode, InkActiveMode::Erase);
            assert_eq!(s.ink_tool_state().previous_writing_tool, kind);
            assert_eq!(s.ink_tool_state().rack_index, rack_idx);

            let back_to_draw = json_of(s.run("ink.toggle_eraser", &p(&[("mode", "toggle")])).expect("toggle back to draw"));
            assert_eq!(back_to_draw["active_mode"], "draw");
            assert_eq!(back_to_draw["eraser"], false);
            assert_eq!(back_to_draw["writing_tool"], kind.id());
            assert_eq!(back_to_draw["rack_index"], rack_idx);
            assert_eq!(s.ink_tool_state().active_mode, InkActiveMode::Draw);
            assert_eq!(s.ink_tool_state().previous_writing_tool, kind);
            assert_eq!(s.ink_tool_state().rack_index, rack_idx);
        }

        // Entering Erase from every non-Draw mode preserves previous_writing_tool and rack_index,
        // and toggling back restores Draw with that exact writing tool and rack_index.
        for start_mode in
            [InkActiveMode::Write, InkActiveMode::Pan, InkActiveMode::Lasso, InkActiveMode::Pick, InkActiveMode::Shape, InkActiveMode::Laser]
        {
            s.sync_writing_tool_metadata(InkPenKind::Highlighter, 5);
            s.set_ink_mode(start_mode);
            let erased = json_of(s.run("ink.toggle_eraser", &p(&[("mode", "")])).expect("empty mode toggles"));
            assert_eq!(erased["active_mode"], "erase");
            assert_eq!(erased["eraser"], true);
            assert_eq!(erased["writing_tool"], "highlighter");
            assert_eq!(erased["rack_index"], 5);

            let restored = json_of(s.run("ink.toggle_eraser", &p(&[("mode", "   ")])).expect("whitespace mode toggles"));
            assert_eq!(restored["active_mode"], "draw");
            assert_eq!(restored["eraser"], false);
            assert_eq!(restored["writing_tool"], "highlighter");
            assert_eq!(restored["rack_index"], 5);
        }

        // Idempotent mode="eraser" / mode="pen" with case and whitespace handling.
        s.select_writing_tool(InkPenKind::FountainPen, 3);
        let e1 = json_of(s.run("ink.toggle_eraser", &p(&[("mode", "  ErAsEr ")])).expect("set eraser"));
        assert_eq!(e1["active_mode"], "erase");
        assert_eq!(e1["eraser"], true);
        let e2 = json_of(s.run("ink.toggle_eraser", &p(&[("mode", "ERASER")])).expect("idempotent eraser"));
        assert_eq!(e2["active_mode"], "erase");
        assert_eq!(e2["writing_tool"], "fountain-pen");
        assert_eq!(e2["rack_index"], 3);

        let p1 = json_of(s.run("ink.toggle_eraser", &p(&[("mode", " Pen ")])).expect("set pen"));
        assert_eq!(p1["active_mode"], "draw");
        assert_eq!(p1["eraser"], false);
        assert_eq!(p1["writing_tool"], "fountain-pen");
        assert_eq!(p1["rack_index"], 3);
        let p2 = json_of(s.run("ink.toggle_eraser", &p(&[("mode", "PEN")])).expect("idempotent pen"));
        assert_eq!(p2["active_mode"], "draw");
        assert_eq!(p2["eraser"], false);
        assert_eq!(p2["writing_tool"], "fountain-pen");
        assert_eq!(p2["rack_index"], 3);

        // Invalid mode returns BadParam without mutating state.
        let before = s.ink_tool_state();
        for bad in ["lasso", "select", "write", "true", "123", "bogus"] {
            let err = s.run("ink.toggle_eraser", &p(&[("mode", bad)]));
            assert!(matches!(err, Err(EngineError::BadParam(_))), "expected BadParam for {bad:?}, got {err:?}");
            assert_eq!(s.ink_tool_state(), before, "state must not mutate on BadParam({bad:?})");
        }
    }

    #[test]
    fn ink_finger_drawing_defaults_false_toggles_sets_and_rejects_bad_params() {
        let t = TempDir::new("eng-finger-drawing");
        let mut s = session(&t);
        assert!(!s.finger_drawing(), "finger_drawing defaults to false");

        // Omitted, empty, whitespace, and "toggle" toggle false -> true -> false.
        let v1 = json_of(s.run("ink.finger_drawing", &p(&[])).expect("omitted toggles"));
        assert_eq!(v1, serde_json::json!({ "finger_drawing": true }));
        assert!(s.finger_drawing());

        let v2 = json_of(s.run("ink.finger_drawing", &p(&[("enabled", "")])).expect("empty toggles"));
        assert_eq!(v2, serde_json::json!({ "finger_drawing": false }));
        assert!(!s.finger_drawing());

        let v3 = json_of(s.run("ink.finger_drawing", &p(&[("enabled", "   ")])).expect("whitespace toggles"));
        assert_eq!(v3, serde_json::json!({ "finger_drawing": true }));
        assert!(s.finger_drawing());

        let v4 = json_of(s.run("ink.finger_drawing", &p(&[("enabled", " ToGgLe ")])).expect("toggle keyword"));
        assert_eq!(v4, serde_json::json!({ "finger_drawing": false }));
        assert!(!s.finger_drawing());

        // Explicit true / false (with case & whitespace).
        let t1 = json_of(s.run("ink.finger_drawing", &p(&[("enabled", " TRUE ")])).expect("set true"));
        assert_eq!(t1, serde_json::json!({ "finger_drawing": true }));
        assert!(s.finger_drawing());
        let t2 = json_of(s.run("ink.finger_drawing", &p(&[("enabled", "true")])).expect("idempotent true"));
        assert_eq!(t2, serde_json::json!({ "finger_drawing": true }));
        assert!(s.finger_drawing());

        let f1 = json_of(s.run("ink.finger_drawing", &p(&[("enabled", " False ")])).expect("set false"));
        assert_eq!(f1, serde_json::json!({ "finger_drawing": false }));
        assert!(!s.finger_drawing());

        // Invalid enabled returns BadParam without mutating state.
        s.set_finger_drawing(true);
        for bad in ["yes", "no", "1", "0", "maybe", "on"] {
            let err = s.run("ink.finger_drawing", &p(&[("enabled", bad)]));
            assert!(matches!(err, Err(EngineError::BadParam(_))), "expected BadParam for {bad:?}, got {err:?}");
            assert!(s.finger_drawing(), "finger_drawing must remain true on BadParam({bad:?})");
        }
    }

    #[test]
    fn hostile_params_for_mode_and_enabled_never_panic() {
        let t = TempDir::new("eng-hostile-ink");
        let mut s = session(&t);
        let long = "x".repeat(10_000);
        let junk = [
            "",
            " ",
            "\u{0}",
            "..",
            "../..",
            "C:\\Windows",
            "/etc",
            "a/b/c",
            "\u{1F600}\u{e9}\u{4e2d}",
            "-1",
            "99999999999999999999",
            "toggle\0",
            "true\nfalse",
            &long,
        ];
        for value in junk {
            let r1 = s.run("ink.toggle_eraser", &p(&[("mode", value)]));
            assert!(!matches!(r1, Err(EngineError::Panicked(_))), "ink.toggle_eraser panicked on {value:?}");
            let r2 = s.run("ink.finger_drawing", &p(&[("enabled", value)]));
            assert!(!matches!(r2, Err(EngineError::Panicked(_))), "ink.finger_drawing panicked on {value:?}");
        }
    }
}
