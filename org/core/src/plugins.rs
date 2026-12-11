//! Local plugins (`plugins/*`, `packages/plugins/sdk`; feature
//! `plugins/*`). A plugin is a folder with `plugin.json`, installed by its
//! path (developer mode). Kite reads and validates the manifest, stores its
//! configuration, and serves the pages it declares; it never runs plugin code
//! in the app's page.
//!
//! Manifest shape:
//! ```json
//! {
//!   "name": "hello",
//!   "version": "1.0.0",
//!   "description": "…",
//!   "contributions": {
//!     "settings": [{ "key": "apiKey", "label": "API key", "type": "string", "required": true }],
//!     "tools": [{ "name": "hello_world", "description": "…" }],
//!     "pages": [{ "key": "home", "title": "Hello", "file": "home.md" }]
//!   }
//! }
//! ```
//!
//! Pages are Markdown/plain text under the plugin folder; a path that escapes
//! the folder is refused. Tools are listed as contributions, not executed by
//! this host (a plugin runtime is a later step).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{OrgError, Result};

/// A setting a plugin asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSetting {
    pub key: String,
    pub label: String,
    /// `string`, `number`, `boolean` or `secret`.
    #[serde(default = "string_kind")]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub help: Option<String>,
}

fn string_kind() -> String {
    "string".into()
}

/// A tool a plugin says it contributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginTool {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

/// A page a plugin contributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPage {
    pub key: String,
    pub title: String,
    pub file: String,
}

/// What a plugin contributes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Contributions {
    pub settings: Vec<PluginSetting>,
    pub tools: Vec<PluginTool>,
    pub pages: Vec<PluginPage>,
}

/// `plugin.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub contributions: Contributions,
}

/// A plugin as stored, with its manifest and enabled state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    /// The folder the plugin was installed from.
    pub path: String,
    pub enabled: bool,
    pub manifest: PluginManifest,
    pub installed_at: String,
    pub updated_at: String,
}

fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 60
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Check a manifest before installing. `folder` is used only for messages.
pub fn check_manifest(m: &PluginManifest) -> Result<()> {
    if !slug(&m.name) {
        return Err(OrgError::invalid(
            "A plugin name is lowercase letters, digits, `-` or `_`",
        ));
    }
    if m.version.trim().is_empty() || m.version.len() > 40 {
        return Err(OrgError::invalid("A plugin needs a version"));
    }
    let mut keys = std::collections::HashSet::new();
    for s in &m.contributions.settings {
        if !slug(&s.key) {
            return Err(OrgError::invalid(format!(
                "Setting key `{}` is lowercase letters, digits, `-` or `_`",
                s.key
            )));
        }
        if !keys.insert(&s.key) {
            return Err(OrgError::invalid(format!(
                "Setting `{}` appears twice",
                s.key
            )));
        }
        if s.label.trim().is_empty() {
            return Err(OrgError::invalid(format!(
                "Setting `{}` needs a label",
                s.key
            )));
        }
        if !matches!(s.kind.as_str(), "string" | "number" | "boolean" | "secret") {
            return Err(OrgError::invalid(format!(
                "Setting `{}` has an unknown type",
                s.key
            )));
        }
    }
    let mut tools = std::collections::HashSet::new();
    for t in &m.contributions.tools {
        if t.name.is_empty()
            || !t
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(OrgError::invalid(format!(
                "Tool `{}` uses letters, digits and `_`",
                t.name
            )));
        }
        if !tools.insert(&t.name) {
            return Err(OrgError::invalid(format!(
                "Tool `{}` appears twice",
                t.name
            )));
        }
    }
    let mut pages = std::collections::HashSet::new();
    for p in &m.contributions.pages {
        if !slug(&p.key) {
            return Err(OrgError::invalid(format!(
                "Page key `{}` is lowercase letters, digits, `-` or `_`",
                p.key
            )));
        }
        if !pages.insert(&p.key) {
            return Err(OrgError::invalid(format!("Page `{}` appears twice", p.key)));
        }
        if p.title.trim().is_empty() {
            return Err(OrgError::invalid(format!("Page `{}` needs a title", p.key)));
        }
        check_page_file(&p.file)?;
    }
    Ok(())
}

/// A page file is a relative Markdown/text path inside the plugin folder.
pub fn check_page_file(file: &str) -> Result<()> {
    let p = std::path::Path::new(file);
    if file.trim().is_empty() || p.is_absolute() || file.contains("..") || file.contains('\\') {
        return Err(OrgError::invalid(
            "A plugin page is a relative path inside the plugin folder",
        ));
    }
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "md" | "markdown" | "txt") {
        return Err(OrgError::invalid("A plugin page is Markdown or text"));
    }
    Ok(())
}

/// Required settings must be present and non-empty in `config`.
pub fn check_config(m: &PluginManifest, config: &Value) -> Result<()> {
    let obj = config
        .as_object()
        .ok_or_else(|| OrgError::invalid("Plugin configuration must be an object"))?;
    for s in m.contributions.settings.iter().filter(|s| s.required) {
        let present = match s.kind.as_str() {
            "boolean" => obj.get(&s.key).and_then(Value::as_bool).is_some(),
            "number" => obj.get(&s.key).and_then(Value::as_f64).is_some(),
            _ => obj
                .get(&s.key)
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty()),
        };
        if !present {
            return Err(OrgError::invalid(format!("`{}` is required", s.label)));
        }
    }
    Ok(())
}

/// Keep only keys the manifest declares (a value for an unknown setting is refused).
pub fn clean_config(m: &PluginManifest, config: &Value) -> Result<Value> {
    let obj = config
        .as_object()
        .ok_or_else(|| OrgError::invalid("Plugin configuration must be an object"))?;
    let known: std::collections::HashSet<&str> = m
        .contributions
        .settings
        .iter()
        .map(|s| s.key.as_str())
        .collect();
    let mut out = Map::new();
    for (k, v) in obj {
        if !known.contains(k.as_str()) {
            return Err(OrgError::invalid(format!(
                "`{k}` isn't a setting this plugin declares"
            )));
        }
        out.insert(k.clone(), v.clone());
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> PluginManifest {
        PluginManifest {
            name: "hello".into(),
            version: "1.0.0".into(),
            description: None,
            contributions: Contributions {
                settings: vec![PluginSetting {
                    key: "api_key".into(),
                    label: "API key".into(),
                    kind: "secret".into(),
                    required: true,
                    help: None,
                }],
                tools: vec![PluginTool {
                    name: "hello_world".into(),
                    description: "Say hi".into(),
                }],
                pages: vec![PluginPage {
                    key: "home".into(),
                    title: "Hello".into(),
                    file: "home.md".into(),
                }],
            },
        }
    }

    #[test]
    fn manifests_are_validated() {
        assert!(check_manifest(&manifest()).is_ok());
        assert!(check_manifest(&PluginManifest {
            name: "Bad Name".into(),
            ..manifest()
        })
        .is_err());
        let mut bad = manifest();
        bad.contributions.pages = vec![PluginPage {
            key: "home".into(),
            title: "Hi".into(),
            file: "../secret.md".into(),
        }];
        assert!(check_manifest(&bad).is_err());
    }

    #[test]
    fn config_requires_declared_required_settings() {
        let m = manifest();
        assert!(check_config(&m, &serde_json::json!({})).is_err());
        assert!(check_config(&m, &serde_json::json!({ "api_key": "x" })).is_ok());
        assert!(clean_config(&m, &serde_json::json!({ "api_key": "x", "other": 1 })).is_err());
        assert_eq!(
            clean_config(&m, &serde_json::json!({ "api_key": "x" })).unwrap(),
            serde_json::json!({ "api_key": "x" })
        );
    }
}
