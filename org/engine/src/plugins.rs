//! Local plugin host (`plugins/*`; feature `plugins/*`). A plugin is
//! a folder with `plugin.json`; install reads and validates it, configuration
//! is checked against the declared settings, and a contributed page is read
//! only from inside that folder. No plugin code runs in the app.
//!
//! Tools are listed as contributions; executing them is a later runtime step.

use std::path::{Path, PathBuf};

use org_core::plugins::{self, Plugin, PluginManifest, PluginPage};
use org_core::{Actor, Id, OrgError, Result};
use serde::Serialize;
use serde_json::Value;

use crate::{Engine, OrgEvent};

/// A contributed page, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPageView {
    pub title: String,
    pub text: String,
}

impl Engine {
    /// Install (or reinstall) the plugin in `path` by reading its `plugin.json`.
    pub fn install_plugin(&self, actor: &Actor, path: &Path) -> Result<Plugin> {
        let dir = path
            .canonicalize()
            .map_err(|_| OrgError::invalid(format!("{} isn't a folder", path.display())))?;
        let file = dir.join("plugin.json");
        let text = std::fs::read_to_string(&file)
            .map_err(|_| OrgError::invalid(format!("{} has no plugin.json", dir.display())))?;
        if text.len() > 256 * 1024 {
            return Err(OrgError::invalid("plugin.json is too large"));
        }
        let manifest: PluginManifest = serde_json::from_str(&text)
            .map_err(|e| OrgError::invalid(format!("plugin.json isn't valid: {e}")))?;
        plugins::check_manifest(&manifest)?;
        // Every declared page must exist inside the folder now, not at first open.
        for p in &manifest.contributions.pages {
            let page = safe_page(&dir, p)?;
            if !page.is_file() {
                return Err(OrgError::invalid(format!("{} is missing", p.file)));
            }
        }
        self.store
            .save_plugin(actor, &dir.to_string_lossy(), &manifest)
    }

    /// A contributed page's text (Markdown or plain text), confined to the plugin folder.
    pub fn plugin_page(&self, plugin_id: &Id, key: &str) -> Result<PluginPageView> {
        let p = self.store.plugin(plugin_id)?;
        let page = p
            .manifest
            .contributions
            .pages
            .iter()
            .find(|x| x.key == key)
            .ok_or_else(|| OrgError::not_found("Plugin page"))?;
        let dir = PathBuf::from(&p.path)
            .canonicalize()
            .map_err(|_| OrgError::invalid("The plugin folder is gone"))?;
        let path = safe_page(&dir, page)?;
        let meta =
            std::fs::metadata(&path).map_err(|_| OrgError::invalid("That page file is missing"))?;
        if !meta.is_file() || meta.len() > 512 * 1024 {
            return Err(OrgError::invalid("A plugin page is a file up to 512 KB"));
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| OrgError::invalid(format!("Couldn't read the page: {e}")))?;
        Ok(PluginPageView {
            title: page.title.clone(),
            text,
        })
    }

    /// Validate and save a company's configuration for a plugin.
    pub fn set_plugin_config(
        &self,
        actor: &Actor,
        plugin_id: &Id,
        org_id: &Id,
        config: &Value,
    ) -> Result<()> {
        let p = self.store.plugin(plugin_id)?;
        let clean = plugins::clean_config(&p.manifest, config)?;
        plugins::check_config(&p.manifest, &clean)?;
        self.store
            .set_plugin_config(actor, plugin_id, org_id, &clean)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(())
    }
}

/// Resolve a declared page inside `dir`, refusing traversal and symlink escapes.
fn safe_page(dir: &Path, page: &PluginPage) -> Result<PathBuf> {
    plugins::check_page_file(&page.file)?;
    let path = dir.join(&page.file);
    let real = path
        .canonicalize()
        .map_err(|_| OrgError::invalid(format!("{} is missing", page.file)))?;
    if !real.starts_with(dir) {
        return Err(OrgError::invalid(
            "A plugin page must stay inside the plugin folder",
        ));
    }
    Ok(real)
}
