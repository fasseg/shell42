//! One-time import of the QML panel's `panel-settings.json` (hidden bar items).

use std::path::Path;

/// QML item key → bar item. `weather` is gone.
const KEYS: &[(&str, &str)] = &[
    ("appMenu", "app_menu"),
    ("currentWorkspace", "workspace"),
    ("windowButtons", "windows"),
    ("tray", "tray"),
    ("cpu", "cpu"),
    ("temperature", "temperature"),
    ("claude", "claude"),
    ("volume", "volume"),
    ("network", "network"),
    ("battery", "battery"),
    ("smetrics", "smetrics"),
    ("clock", "clock"),
    ("workspaceMenu", "workspace_menu"),
    ("displays", "displays"),
    ("power", "power"),
];

/// Bar items left after dropping the ones `json` marks disabled.
pub fn items_from_panel_settings(json: &str) -> Option<Vec<String>> {
    // Tiny format ({"disabled": {"key": true, …}}): no JSON dependency needed.
    let start = json.find("\"disabled\"")?;
    let body = &json[start..];
    let body = &body[body.find('{')? + 1..body.find('}')?];
    let off: Vec<&str> = body
        .split(',')
        .filter_map(|kv| {
            let (k, v) = kv.split_once(':')?;
            (v.trim() == "true").then(|| k.trim().trim_matches('"'))
        })
        .collect();
    let hidden: Vec<&str> = KEYS.iter().filter(|(q, _)| off.contains(q)).map(|(_, n)| *n).collect();
    Some(crate::DEFAULT_ITEMS.iter().filter(|i| !hidden.contains(i)).map(|s| (*s).to_owned()).collect())
}

/// Writes `config.toml` from `panel-settings.json` when only the latter exists.
/// Returns whether anything was imported; the old file is left alone.
pub fn panel_settings(dir: &Path) -> std::io::Result<bool> {
    let cfg = dir.join("config.toml");
    if cfg.exists() {
        return Ok(false);
    }
    let Ok(json) = std::fs::read_to_string(dir.join("panel-settings.json")) else { return Ok(false) };
    let Some(items) = items_from_panel_settings(&json) else { return Ok(false) };
    if items.len() == crate::DEFAULT_ITEMS.len() {
        return Ok(false);
    }
    crate::edit::set_list(&cfg, &["bar", "items"], &items)?;
    let body = std::fs::read_to_string(&cfg)?;
    std::fs::write(&cfg, format!("# shell42 configuration. The settings dialog edits it in place; comments survive.\n\n{body}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_disabled() {
        let v = items_from_panel_settings("{\n \"disabled\": {\n \"power\": true, \"weather\": true, \"cpu\": false, \"appMenu\": true\n }\n}").unwrap();
        assert!(!v.iter().any(|i| i == "power" || i == "app_menu"));
        assert!(v.iter().any(|i| i == "cpu"));
        assert_eq!(v.len(), crate::DEFAULT_ITEMS.len() - 2);
        assert!(items_from_panel_settings("{}").is_none());
    }

    #[test]
    fn writes_once() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("panel-settings.json"), "{\"disabled\":{\"power\":true}}").unwrap();
        assert!(panel_settings(d.path()).unwrap());
        let c = crate::Config::load(&d.path().join("config.toml")).unwrap();
        assert!(!c.bar.items.iter().any(|i| i == "power"));
        assert!(std::fs::read_to_string(d.path().join("config.toml")).unwrap().starts_with("# shell42"));
        assert!(!panel_settings(d.path()).unwrap());
    }
}
