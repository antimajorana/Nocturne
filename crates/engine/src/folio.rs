//! Device-only display and interaction preferences. Keep them out of notebook files.
use crate::{EngineError, Output, Params, Session};
use nocturne_store::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KEY: &str = "ui.folio";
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
        }
    }
}
impl FolioOptions {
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
                _ => Value::String(v.clone()),
            };
        }
    }
    let _: FolioOptions = serde_json::from_value(value.clone()).map_err(|e| EngineError::BadParam(e.to_string()))?;
    if !p.is_empty() {
        s.settings.set(KEY, &value.to_string())?;
    }
    Ok(Output::Json(value))
}
