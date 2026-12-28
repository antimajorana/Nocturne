//! Per-device views. A page's own ID survives notebook and section moves.
//! Neither navigation nor a bookmark edits the page or triggers notebook sync.
use crate::{EngineError, Output, Params, Session, commands::req};
use nocturne_model::NodeKind;
use nocturne_store::tree;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Viewpoint {
    pub zoom: u32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub scroll: f32,
    pub fit_width: bool,
}

impl Viewpoint {
    pub fn valid(self) -> bool {
        (15..=250).contains(&self.zoom) && self.pan_x.abs() <= 1.0e6 && self.pan_y.abs() <= 1.0e6 && (0.0..=1.0e7).contains(&self.scroll)
    }
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanvasState {
    pub last: Option<Viewpoint>,
    pub bookmarks: BTreeMap<String, Viewpoint>,
}

fn key(path: &Path) -> Result<String, EngineError> {
    let node = tree::read_node(path).ok_or_else(|| EngineError::BadParam("unknown page".into()))?;
    if node.kind != NodeKind::Page {
        return Err(EngineError::BadParam("expected a page".into()));
    }
    let identity = if node.id.is_empty() { path.to_string_lossy() } else { node.id.into() };
    use sha2::{Digest, Sha256};
    Ok(format!("canvas_{:x}", Sha256::digest(identity.as_bytes())))
}

pub(crate) fn canvas(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let path = s.resolve(req(p, "path")?)?;
    let key = key(&path)?;
    let mut state: CanvasState = match s.settings.get(&key) {
        None => CanvasState::default(),
        Some(raw) => serde_json::from_str(&raw).map_err(|e| EngineError::BadParam(format!("invalid canvas settings: {e}")))?,
    };
    state.last = state.last.filter(|point| point.valid());
    state.bookmarks.retain(|_, point| point.valid());
    let action = p.get("action").map_or("get", String::as_str);
    let bookmark = || {
        let name = req(p, "name")?.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(EngineError::BadParam("expected a bookmark name of 1–80 characters".into()));
        }
        Ok(name.to_owned())
    };
    match action {
        "get" => return Ok(Output::Json(json!(state))),
        "remember" | "bookmark" => {
            let at = serde_json::from_str::<Viewpoint>(req(p, "view")?)
                .ok()
                .filter(|v| v.valid())
                .ok_or_else(|| EngineError::BadParam("invalid canvas view".into()))?;
            if action == "remember" {
                state.last = Some(at);
            } else {
                let name = bookmark()?;
                if !state.bookmarks.contains_key(&name) && state.bookmarks.len() >= 256 {
                    return Err(EngineError::BadParam("maximum 256 bookmarks per page".into()));
                }
                state.bookmarks.insert(name, at);
            }
        }
        "remove" => {
            state.bookmarks.remove(&bookmark()?);
        }
        "jump" => {
            let name = bookmark()?;
            state.last = Some(*state.bookmarks.get(&name).ok_or_else(|| EngineError::BadParam("unknown bookmark".into()))?);
        }
        _ => return Err(EngineError::BadParam("unknown canvas action".into())),
    }
    let result = json!(state);
    s.settings.set(&key, &result.to_string())?;
    Ok(Output::Json(result))
}

/// A resolved instruction for the active window. The caller owns transient panes and
/// unsaved drawings. Only the user's chosen tab strip preference is persisted.
pub(crate) fn workspace(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let action = req(p, "action")?;
    let mut result = json!({"action":action});
    match action {
        "split" | "pin" | "last_stroke" => {
            let path = s.resolve(req(p, "path")?)?;
            if tree::page_file(&path).is_none() {
                return Err(EngineError::BadParam("expected a page".into()));
            }
            result["path"] = json!(path);
        }
        "tabs" | "focus" => {
            let enabled = req(p, "enabled")?.parse::<bool>().map_err(|_| EngineError::BadParam("expected true or false".into()))?;
            if action == "tabs" {
                s.settings.set("show_recent_tabs", if enabled { "true" } else { "false" })?;
            }
            result["enabled"] = json!(enabled);
        }
        "unpin" | "unsplit" | "scratchpad" | "save_scratchpad" | "discard_scratchpad" => {}
        _ => return Err(EngineError::BadParam("unknown workspace action".into())),
    }
    Ok(Output::Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{Settings, ops, testing::TempDir};

    #[test]
    fn named_views_follow_a_page_and_never_rewrite_the_note() {
        let t = TempDir::new("canvas-view");
        let settings = Settings::at(t.path().join("settings.toml"));
        let mut s = Session::new(&t.path().join("notes"), settings.clone()).expect("session");
        let nb = ops::create_notebook(s.root(), "Notes", None, &settings).expect("notebook");
        let section = ops::create_node(&nb, "One", NodeKind::Section, None, &settings).expect("section");
        let page = ops::create_node(&section, "Page", NodeKind::Page, None, &settings).expect("page");
        let file = tree::page_file(&page).expect("file").1;
        let before = std::fs::read(&file).expect("original");
        let at = Viewpoint { zoom: 123, pan_x: -0.5, pan_y: 30.0, scroll: 120.0, fit_width: false };
        let mut p: Params = [
            ("path", page.to_string_lossy().to_string()),
            ("name", "Test / 中".into()),
            ("action", "bookmark".into()),
            ("view", json!(at).to_string()),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into();
        s.run("view.canvas", &p).expect("bookmark");
        p.insert("action".into(), "jump".into());
        let Output::Json(out) = s.run("view.canvas", &p).expect("jump") else { panic!("expected view data") };
        assert_eq!(out["last"], json!(at));
        assert_eq!(std::fs::read(&file).expect("still there"), before);
        let moved = section.join("moved");
        std::fs::rename(&page, &moved).expect("move");
        p.insert("path".into(), moved.to_string_lossy().into());
        s.run("view.canvas", &p).expect("jump after move");
        p.insert("action".into(), "remove".into());
        s.run("view.canvas", &p).expect("removed");
        p.insert("action".into(), "jump".into());
        assert!(s.run("view.canvas", &p).is_err());
        p.insert("action".into(), "remember".into());
        p.insert("view".into(), json!(Viewpoint { zoom: 0, ..at }).to_string());
        assert!(s.run("view.canvas", &p).is_err());
        p.insert("action".into(), "split".into());
        s.run("view.workspace", &p).expect("resolved");
        p.insert("action".into(), "tabs".into());
        assert!(s.run("view.workspace", &p).is_err());
        p.insert("enabled".into(), "false".into());
        s.run("view.workspace", &p).expect("tabs preference");
        assert_eq!(settings.get("show_recent_tabs").as_deref(), Some("false"));
    }
}
