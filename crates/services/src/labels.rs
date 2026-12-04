//! Custom window-button labels keyed by window class, persisted in
//! `$XDG_CONFIG_HOME/shell42/labels.toml`. Kept apart from `config.toml` because it is written
//! from the UI, and rewriting the user's hand-edited config on every rename would be rude.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    labels: BTreeMap<String, String>,
}

#[derive(Debug)]
pub struct Labels {
    path: PathBuf,
    map: BTreeMap<String, String>,
}

impl Labels {
    /// Loads `labels.toml` from `dir`, migrating `window-button-labels.json` once if the TOML
    /// file does not exist yet. The JSON file is left untouched.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("labels.toml");
        let map = match std::fs::read_to_string(&path) {
            Ok(t) => toml::from_str::<File>(&t).map(|f| f.labels).unwrap_or_else(|e| {
                log::error!("{}: {e}", path.display());
                BTreeMap::new()
            }),
            Err(_) => {
                let legacy = std::fs::read_to_string(dir.join("window-button-labels.json"))
                    .ok()
                    .and_then(|t| serde_json::from_str::<File>(&t).ok())
                    .map(|f| f.labels)
                    .unwrap_or_default();
                if !legacy.is_empty() {
                    log::info!("migrated {} window labels from window-button-labels.json", legacy.len());
                }
                legacy
            }
        };
        let me = Self { path, map };
        if !me.map.is_empty() && !me.path.exists() {
            me.save();
        }
        me
    }

    /// Re-reads the file (external edit).
    pub fn reload(&mut self) {
        let dir = self.path.parent().map(Path::to_path_buf).unwrap_or_default();
        *self = Self::load(&dir);
    }

    pub fn get(&self, class: &str) -> Option<&str> {
        self.map.get(class).map(String::as_str)
    }

    /// Sets or (for an empty/whitespace label) removes the label of `class`, then persists.
    pub fn set(&mut self, class: &str, label: &str) {
        let label = label.trim();
        if label.is_empty() {
            self.map.remove(class);
        } else {
            self.map.insert(class.to_owned(), label.to_owned());
        }
        self.save();
    }

    /// Custom label, else the title's leading segment (before " – "/" — "), else the
    /// lowercased class.
    pub fn display_for(&self, class: &str, title: &str) -> String {
        if let Some(l) = self.get(class) {
            return l.to_owned();
        }
        let seg = title.split(" \u{2013} ").next().unwrap_or("").split(" \u{2014} ").next().unwrap_or("").trim();
        if !seg.is_empty() { seg.to_owned() } else { class.to_lowercase() }
    }

    fn save(&self) {
        let text = match toml::to_string(&File { labels: self.map.clone() }) {
            Ok(t) => t,
            Err(e) => return log::error!("labels: {e}"),
        };
        let tmp = self.path.with_extension("toml.tmp");
        let res = std::fs::create_dir_all(self.path.parent().unwrap_or(Path::new(".")))
            .and_then(|()| std::fs::write(&tmp, text))
            .and_then(|()| std::fs::rename(&tmp, &self.path));
        if let Err(e) = res {
            log::error!("{}: {e}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_set_reset() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("window-button-labels.json"), r#"{"labels":{"brave-browser":"Browser"}}"#).unwrap();
        let mut l = Labels::load(dir.path());
        assert_eq!(l.get("brave-browser"), Some("Browser"));
        assert!(dir.path().join("labels.toml").exists());

        l.set("kitty", "  Term ");
        let l2 = Labels::load(dir.path());
        assert_eq!(l2.get("kitty"), Some("Term"));

        l.set("kitty", "   ");
        assert_eq!(Labels::load(dir.path()).get("kitty"), None);
    }

    #[test]
    fn display_rules() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = Labels::load(dir.path());
        l.set("x", "Custom");
        assert_eq!(l.display_for("x", "a – b"), "Custom");
        assert_eq!(l.display_for("jetbrains-idea", "proj – file.rs"), "proj");
        assert_eq!(l.display_for("Foot", ""), "foot");
    }
}
