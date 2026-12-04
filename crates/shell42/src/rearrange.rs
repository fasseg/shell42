//! "Rearrange windows": one window per workspace on a monitor, starting at the monitor's
//! first workspace rule, skipping workspaces that belong elsewhere.

use hypr::{Client, Monitor};
use std::collections::HashSet;

fn rule_hits(s: &str, m: &Monitor) -> bool {
    s == m.name || s.strip_prefix("desc:").is_some_and(|d| m.description.starts_with(d.trim()))
}

/// Lua statements for `eval`, or `None` when nothing has to move.
pub fn plan(rules: &serde_json::Value, mon: &Monitor, clients: &[Client]) -> Option<String> {
    let mut own = Vec::new();
    let mut blocked = HashSet::new();
    for r in rules.as_array().into_iter().flatten() {
        let ws = r["workspaceString"].as_str().unwrap_or_default().trim();
        let Some(m) = r["monitor"].as_str().filter(|m| !m.is_empty()) else { continue };
        let Ok(id) = ws.parse::<i64>() else { continue };
        if id <= 0 || id.to_string() != ws {
            continue;
        }
        if rule_hits(m, mon) {
            own.push(id);
        } else {
            blocked.insert(id);
        }
    }
    let mut wins: Vec<&Client> = Vec::new();
    for c in clients.iter().filter(|c| c.workspace.id > 0) {
        if c.monitor == mon.id {
            wins.push(c);
        } else {
            blocked.insert(c.workspace.id);
        }
    }
    if wins.is_empty() {
        return None;
    }
    wins.sort_by_key(|c| (c.workspace.id, c.at[0], c.at[1]));
    let mut next = own.iter().copied().min().unwrap_or(wins[0].workspace.id);
    let mut lua = String::new();
    let mut focused = None;
    for w in wins {
        while blocked.contains(&next) {
            next += 1;
        }
        let sel = hypr::lua_str(&format!("address:{}", w.address));
        if w.workspace.id != next {
            lua += &format!("hl.dispatch(hl.dsp.window.move({{ workspace = {next}, window = {sel} }})) ");
        }
        if w.focus_history_id == 0 {
            focused = Some(sel);
        }
        next += 1;
    }
    if lua.is_empty() {
        return None;
    }
    if let Some(f) = focused {
        lua += &format!("hl.dispatch(hl.dsp.focus({{ window = {f} }}))");
    }
    Some(lua)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn client(addr: &str, ws: i64, mon: i64, x: i32, focus: i64) -> Client {
        serde_json::from_value(json!({
            "address": addr, "at": [x, 0], "size": [10, 10], "workspace": {"id": ws, "name": ws.to_string()},
            "monitor": mon, "focusHistoryID": focus
        }))
        .unwrap()
    }

    #[test]
    fn packs_windows_skipping_foreign_workspaces() {
        let mon: Monitor = serde_json::from_value(json!({
            "id": 1, "name": "DP-8", "description": "Dell U2719D", "width": 2560, "height": 1440, "x": 0, "y": 0, "scale": 1.0
        }))
        .unwrap();
        let rules = json!([
            {"workspaceString": "2", "monitor": "desc:Dell U2719D"},
            {"workspaceString": "3", "monitor": "eDP-1"},
        ]);
        let clients = vec![client("0xa", 2, 1, 0, 1), client("0xb", 2, 1, 50, 0), client("0xc", 7, 1, 0, 2), client("0xd", 5, 0, 0, 3)];
        let lua = plan(&rules, &mon, &clients).unwrap();
        // 0xa stays on 2, 0xb → 4 (3 is eDP-1's), 0xc → 6 (5 has a window elsewhere).
        assert!(!lua.contains("\"address:0xa\" }))"));
        assert!(lua.contains("workspace = 4, window = \"address:0xb\""));
        assert!(lua.contains("workspace = 6, window = \"address:0xc\""));
        assert!(lua.ends_with("hl.dispatch(hl.dsp.focus({ window = \"address:0xb\" }))"));
    }
}
