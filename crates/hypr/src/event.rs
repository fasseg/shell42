//! `.socket2.sock` event lines: `name>>data`, comma-separated fields.

/// Events the shell cares about. Window addresses are normalised to `0x`-prefixed form.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Workspace { id: i64, name: String },
    FocusedMonitor { monitor: String, workspace_id: i64 },
    ActiveWindow { address: Option<String> },
    OpenWindow { address: String, workspace: String, class: String, title: String },
    CloseWindow { address: String },
    MoveWindow { address: String, workspace_id: i64 },
    WindowTitle { address: String },
    CreateWorkspace { id: i64, name: String },
    DestroyWorkspace { id: i64, name: String },
    MoveWorkspace { id: i64, monitor: String },
    MonitorAdded { name: String },
    MonitorRemoved { name: String },
    ConfigReloaded,
    Other { name: String, data: String },
}

fn addr(s: &str) -> String {
    if s.starts_with("0x") { s.to_owned() } else { format!("0x{s}") }
}

/// Parses one event line. Returns `None` for malformed lines.
pub fn parse_event(line: &str) -> Option<Event> {
    let (name, data) = line.split_once(">>")?;
    let f = |n: usize| data.splitn(n, ',').map(str::to_owned).collect::<Vec<_>>();
    let id = |s: &str| s.parse::<i64>().ok();
    Some(match name {
        "workspacev2" => {
            let v = f(2);
            Event::Workspace { id: id(v.first()?)?, name: v.get(1)?.clone() }
        }
        "focusedmonv2" => {
            let v = f(2);
            Event::FocusedMonitor { monitor: v.first()?.clone(), workspace_id: id(v.get(1)?)? }
        }
        "activewindowv2" => Event::ActiveWindow {
            address: (!data.is_empty() && data != ",").then(|| addr(data)),
        },
        "openwindow" => {
            let v = f(4);
            Event::OpenWindow {
                address: addr(v.first()?),
                workspace: v.get(1)?.clone(),
                class: v.get(2)?.clone(),
                title: v.get(3).cloned().unwrap_or_default(),
            }
        }
        "closewindow" => Event::CloseWindow { address: addr(data) },
        "movewindowv2" => {
            let v = f(3);
            Event::MoveWindow { address: addr(v.first()?), workspace_id: id(v.get(1)?)? }
        }
        "windowtitlev2" => Event::WindowTitle { address: addr(f(2).first()?) },
        "createworkspacev2" => {
            let v = f(2);
            Event::CreateWorkspace { id: id(v.first()?)?, name: v.get(1)?.clone() }
        }
        "destroyworkspacev2" => {
            let v = f(2);
            Event::DestroyWorkspace { id: id(v.first()?)?, name: v.get(1)?.clone() }
        }
        "moveworkspacev2" => {
            let v = f(3);
            Event::MoveWorkspace { id: id(v.first()?)?, monitor: v.get(2)?.clone() }
        }
        "monitoraddedv2" => Event::MonitorAdded { name: f(3).get(1)?.clone() },
        "monitorremovedv2" => Event::MonitorRemoved { name: f(3).get(1)?.clone() },
        "configreloaded" => Event::ConfigReloaded,
        _ => Event::Other { name: name.to_owned(), data: data.to_owned() },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(
            parse_event("openwindow>>5555d7007b70,5,jetbrains-idea,a, b – c"),
            Some(Event::OpenWindow {
                address: "0x5555d7007b70".into(),
                workspace: "5".into(),
                class: "jetbrains-idea".into(),
                title: "a, b – c".into(),
            })
        );
        assert_eq!(
            parse_event("movewindowv2>>abc,7,7"),
            Some(Event::MoveWindow { address: "0xabc".into(), workspace_id: 7 })
        );
        assert_eq!(parse_event("activewindowv2>>"), Some(Event::ActiveWindow { address: None }));
        assert_eq!(parse_event("configreloaded>>"), Some(Event::ConfigReloaded));
        assert_eq!(
            parse_event("monitoraddedv2>>2,DP-11,Dell"),
            Some(Event::MonitorAdded { name: "DP-11".into() })
        );
        assert_eq!(parse_event("garbage"), None);
    }
}
