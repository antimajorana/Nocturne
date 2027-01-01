//! Device-only display and interaction preferences. Keep them out of notebook files.
use crate::{EngineError, Output, Params, Session, ToolbarDock};
use nocturne_model::PaperColor;
use nocturne_store::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const KEY: &str = "ui.folio";
const DEFAULT_PAPER_KEY: &str = "ui.default_paper";
const THEME_PAPER: &str = "theme";

/// Device-wide paper colour for pages that inherit their appearance.
pub fn default_paper(settings: &Settings) -> Option<PaperColor> {
    settings.get(DEFAULT_PAPER_KEY).and_then(|value| PaperColor::parse(&value))
}

pub(crate) fn configure_default_paper(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    if p.keys().any(|key| key != "colour") {
        return Err(EngineError::BadParam("ui.default_paper accepts only the colour parameter".into()));
    }
    let colour = match p.get("colour").map(|value| value.trim()) {
        None => default_paper(&s.settings),
        Some(value) if value.eq_ignore_ascii_case(THEME_PAPER) => None,
        Some(value) => Some(PaperColor::parse(value).ok_or_else(|| EngineError::BadParam("colour must be theme, a named tint or #RRGGBB".into()))?),
    };
    let id = colour.map_or_else(|| THEME_PAPER.into(), PaperColor::id);
    if !p.is_empty() {
        s.settings.set(DEFAULT_PAPER_KEY, &id)?;
    }
    Ok(Output::Json(serde_json::json!({"colour": id})))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paper {
    Auto,
    Original,
    Warm,
    Night,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkspaceLayout {
    Portrait,
    Landscape,
    Split,
}

impl WorkspaceLayout {
    pub fn for_size(width: f32, height: f32) -> Self {
        if width < 600.0 || (width < 760.0 && height >= width * 1.45) {
            Self::Split
        } else if width < height {
            Self::Portrait
        } else {
            Self::Landscape
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Portrait => 0,
            Self::Landscape => 1,
            Self::Split => 2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspacePlacement {
    pub header: Option<Corner>,
    pub map: Option<Corner>,
    pub pens: Option<DockEdge>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdge {
    Bottom,
    Top,
    Left,
    Right,
}

impl From<DockEdge> for ToolbarDock {
    fn from(edge: DockEdge) -> Self {
        match edge {
            DockEdge::Bottom => Self::Bottom,
            DockEdge::Top => Self::Top,
            DockEdge::Left => Self::Left,
            DockEdge::Right => Self::Right,
        }
    }
}

impl From<ToolbarDock> for DockEdge {
    fn from(edge: ToolbarDock) -> Self {
        match edge {
            ToolbarDock::Bottom => Self::Bottom,
            ToolbarDock::Top => Self::Top,
            ToolbarDock::Left => Self::Left,
            ToolbarDock::Right => Self::Right,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FolioOptions {
    pub header: Corner,
    pub map: Corner,
    pub paper: Paper,
    pub smart_zoom: bool,
    pub low_power: bool,
    pub reduce_motion: bool,
    pub opaque: bool,
    pub peek_links: bool,
    pub adaptive: bool,
    pub quick_undo: bool,
    pub quick_redo: bool,
    pub quick_fit: bool,
    pub quick_settings: bool,
    pub layouts: [WorkspacePlacement; 3],
}

impl Default for FolioOptions {
    fn default() -> Self {
        Self {
            header: Corner::TopLeft,
            map: Corner::TopRight,
            paper: Paper::Auto,
            smart_zoom: true,
            low_power: false,
            reduce_motion: false,
            opaque: false,
            peek_links: false,
            adaptive: true,
            quick_undo: true,
            quick_redo: true,
            quick_fit: false,
            quick_settings: false,
            layouts: Default::default(),
        }
    }
}
impl FolioOptions {
    pub fn placement(&self, layout: WorkspaceLayout) -> WorkspacePlacement {
        self.layouts[layout.index()]
    }

    pub fn placement_mut(&mut self, layout: WorkspaceLayout) -> &mut WorkspacePlacement {
        &mut self.layouts[layout.index()]
    }

    pub fn resolved(mut self, layout: WorkspaceLayout) -> Self {
        let placement = self.placement(layout);
        self.header = placement.header.unwrap_or(self.header);
        self.map = placement.map.unwrap_or(self.map);
        self
    }

    pub fn load(settings: &Settings) -> Self {
        settings.get(KEY).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
    }

    pub fn params(self) -> Params {
        match serde_json::json!(self) {
            Value::Object(entries) => entries
                .into_iter()
                .map(|(key, value)| {
                    (
                        key,
                        match value {
                            Value::String(s) => s,
                            v => v.to_string(),
                        },
                    )
                })
                .collect(),
            _ => Params::default(),
        }
    }
}

pub(crate) fn configure(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let mut value = serde_json::json!(FolioOptions::load(&s.settings));
    if p.get("reset").is_some_and(|v| v == "true") && p.len() == 1 {
        value = serde_json::json!(FolioOptions::default());
    } else {
        for (k, v) in p {
            value[k] = match v.as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ if k == "layouts" => serde_json::from_str(v).map_err(|e| EngineError::BadParam(e.to_string()))?,
                _ => Value::String(v.clone()),
            };
        }
    }
    // Fill omitted layout fields once so a command returns the same values
    // that the settings reader will see on the next launch.
    let options: FolioOptions = serde_json::from_value(value).map_err(|e| EngineError::BadParam(e.to_string()))?;
    let value = serde_json::json!(options);
    if !p.is_empty() {
        s.settings.set(KEY, &value.to_string())?;
    }
    Ok(Output::Json(value))
}
