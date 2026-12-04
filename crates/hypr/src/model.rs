use serde::Deserialize;

/// Workspace reference as embedded in monitors and clients.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct WorkspaceRef {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub refresh_rate: f64,
    pub x: i32,
    pub y: i32,
    #[serde(default)]
    pub active_workspace: WorkspaceRef,
    #[serde(default)]
    pub special_workspace: WorkspaceRef,
    pub scale: f64,
    #[serde(default)]
    pub transform: i32,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub available_modes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub monitor: String,
    #[serde(default, rename = "monitorID")]
    pub monitor_id: Option<i64>,
    #[serde(default)]
    pub windows: u32,
    #[serde(default)]
    pub hasfullscreen: bool,
    #[serde(default)]
    pub lastwindow: String,
    #[serde(default)]
    pub lastwindowtitle: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Client {
    /// Always `0x`-prefixed; usable as `address:<this>` window selector.
    pub address: String,
    #[serde(default)]
    pub mapped: bool,
    #[serde(default)]
    pub hidden: bool,
    pub at: [i32; 2],
    pub size: [i32; 2],
    pub workspace: WorkspaceRef,
    #[serde(default)]
    pub floating: bool,
    pub monitor: i64,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub initial_class: String,
    #[serde(default)]
    pub pid: i64,
    #[serde(default)]
    pub fullscreen: i32,
    #[serde(default, rename = "focusHistoryID")]
    pub focus_history_id: i64,
}

impl Client {
    /// Window selector for Lua dispatchers.
    pub fn selector(&self) -> String {
        format!("address:{}", self.address)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_shapes() {
        let m: Monitor = serde_json::from_str(
            r#"{"id":0,"name":"eDP-1","description":"x","width":3072,"height":1920,"refreshRate":60.001,
            "x":0,"y":0,"activeWorkspace":{"address":"20","id":20,"type":"normal","name":"20"},
            "specialWorkspace":{"address":"","type":"","name":""},"reserved":[0,0,0,52],
            "scale":1.3333334,"transform":0,"focused":false,"disabled":false,"availableModes":["3072x1920@60.00Hz"]}"#,
        )
        .unwrap();
        assert_eq!(m.active_workspace.id, 20);
        assert_eq!(m.special_workspace.id, 0);

        let c: Client = serde_json::from_str(
            r#"{"address":"0x5555d7007b70","mapped":true,"hidden":false,"at":[2308,4],"size":[2552,1380],
            "workspace":{"address":"5","id":5,"type":"normal","name":"5"},"floating":false,"monitor":1,
            "class":"jetbrains-idea","title":"t","initialClass":"jetbrains-idea","pid":1,"fullscreen":0,
            "focusHistoryID":8}"#,
        )
        .unwrap();
        assert_eq!(c.selector(), "address:0x5555d7007b70");
        assert_eq!(c.focus_history_id, 8);
    }
}
