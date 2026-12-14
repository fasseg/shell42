//! Client for the `smetrics daemon` user service: NDJSON over `$XDG_RUNTIME_DIR/smetrics.sock`.
//! Topics are kept as raw JSON (`serde_json::Value`); the popup renders whatever is present.

use crate::runtime::{Sink, Update};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

pub const TOPICS: &[&str] = &[
    "cpu", "mem", "net", "disk", "temps", "services", "ports", "smart", "updates", "alerts", "timers", "users",
    "containers", "procs", "raid", "intel",
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Server {
    pub name: String,
    pub addr: String,
    /// connecting | connected | disconnected | auth_failed | inactive
    pub status: String,
    pub hostname: Option<String>,
    pub last_error: Option<String>,
    pub info: Value,
    pub topics: BTreeMap<String, Value>,
    pub alerts: Vec<Value>,
    pub alert_count: usize,
    pub max_severity: Option<String>,
    /// The server publishes attack intel (`intel` topic; payload not kept, smetrics-gui shows it).
    pub intel: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Smetrics {
    /// The daemon socket is answering.
    pub connected: bool,
    /// In daemon order.
    pub servers: Vec<Server>,
    pub ssid: Option<String>,
    pub wired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Daemon not answering.
    Down,
    Ok,
    Warn,
    /// Every server is network-gated (inactive): the pill hides.
    Hidden,
}

pub fn severity_rank(s: Option<&str>) -> u8 {
    match s {
        Some("critical") => 3,
        Some("warning") => 2,
        Some("info") => 1,
        _ => 0,
    }
}

impl Smetrics {
    fn active(&self) -> impl Iterator<Item = &Server> {
        self.servers.iter().filter(|s| s.status != "inactive")
    }

    pub fn alert_count(&self) -> usize {
        self.active().map(|s| s.alert_count).sum()
    }

    pub fn unreachable(&self) -> usize {
        self.active().filter(|s| s.status == "disconnected" || s.status == "auth_failed").count()
    }

    pub fn max_severity(&self) -> Option<&str> {
        self.active().filter_map(|s| s.max_severity.as_deref()).max_by_key(|s| severity_rank(Some(s)))
    }

    pub fn health(&self) -> Health {
        if !self.connected {
            Health::Down
        } else if !self.servers.is_empty() && self.active().next().is_none() {
            Health::Hidden
        } else if self.alert_count() > 0 || self.unreachable() > 0 {
            Health::Warn
        } else {
            Health::Ok
        }
    }

    /// Severity for the warn indicator: unreachable servers count as at least "warning".
    pub fn health_severity(&self) -> &str {
        match self.max_severity() {
            Some(s) if severity_rank(Some(s)) >= 2 || self.unreachable() == 0 => s,
            _ => "warning",
        }
    }

    fn server(&mut self, name: &str) -> &mut Server {
        if let Some(i) = self.servers.iter().position(|s| s.name == name) {
            return &mut self.servers[i];
        }
        self.servers.push(Server { name: name.into(), status: "connecting".into(), ..Default::default() });
        self.servers.last_mut().expect("just pushed")
    }

    /// Folds one daemon message into the state. Returns true if anything changed.
    pub fn apply(&mut self, msg: &Value) -> bool {
        let before = self.clone();
        let s = |v: &Value| v.as_str().map(str::to_owned);
        match msg["type"].as_str() {
            Some("servers") => {
                let old = std::mem::take(&mut self.servers);
                for e in msg["servers"].as_array().into_iter().flatten() {
                    let name = e["name"].as_str().unwrap_or_default().to_owned();
                    let mut srv = old.iter().find(|o| o.name == name).cloned().unwrap_or_default();
                    srv.name = name;
                    srv.addr = e["addr"].as_str().unwrap_or_default().into();
                    srv.status = e["status"].as_str().unwrap_or("connecting").into();
                    srv.last_error = s(&e["last_error"]);
                    srv.hostname = s(&e["hostname"]).or(srv.hostname);
                    if srv.alerts.is_empty() {
                        srv.alert_count = e["alerts"].as_u64().unwrap_or(0) as usize;
                        srv.max_severity = s(&e["max_severity"]);
                    }
                    self.servers.push(srv);
                }
                self.network(&msg["network"]);
            }
            Some("network") => self.network(msg),
            Some("state") => {
                let Some(name) = msg["server"].as_str() else { return false };
                let srv = self.server(name);
                srv.status = msg["status"].as_str().unwrap_or("connecting").into();
                srv.info = msg["info"].clone();
                if let Some(h) = msg["info"]["hostname"].as_str() {
                    srv.hostname = Some(h.into());
                }
                srv.topics = msg["topics"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
                srv.intel = srv.topics.remove("intel").is_some_and(|v| !v.is_null());
                set_alerts(srv, &msg["alerts"]);
            }
            Some("update") => {
                let (Some(name), Some(topic)) = (msg["server"].as_str(), msg["topic"].as_str()) else { return false };
                let srv = self.server(name);
                if topic == "intel" {
                    srv.intel = !msg["data"].is_null();
                    return srv.intel != before.servers.iter().find(|s| s.name == name).is_some_and(|s| s.intel);
                }
                srv.topics.insert(topic.into(), msg["data"].clone());
                if topic == "alerts" {
                    set_alerts(srv, &msg["data"]);
                }
            }
            Some("status") => {
                let Some(name) = msg["server"].as_str() else { return false };
                let srv = self.server(name);
                srv.status = msg["status"].as_str().unwrap_or("connecting").into();
                srv.last_error = s(&msg["last_error"]);
            }
            Some("error") => log::warn!("smetrics: {}", msg["message"]),
            _ => {}
        }
        *self != before
    }

    fn network(&mut self, n: &Value) {
        self.ssid = n["ssid"].as_str().map(str::to_owned);
        self.wired = n["wired"].as_bool().unwrap_or(false);
    }
}

fn set_alerts(srv: &mut Server, alerts: &Value) {
    srv.alerts = alerts.as_array().cloned().unwrap_or_default();
    srv.alert_count = srv.alerts.len();
    srv.max_severity = srv
        .alerts
        .iter()
        .filter_map(|a| a["severity"].as_str())
        .max_by_key(|s| severity_rank(Some(s)))
        .map(str::to_owned);
}

pub fn socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| "/tmp".into()).join("smetrics.sock")
}

async fn session(sink: &Sink, state: &mut Smetrics, cmds: &mut tokio::sync::mpsc::UnboundedReceiver<Value>) -> std::io::Result<()> {
    let stream = UnixStream::connect(socket_path()).await?;
    let (rd, mut wr) = stream.into_split();
    for cmd in [
        json!({"cmd": "list_servers"}),
        json!({"cmd": "subscribe", "mode": "full", "servers": ["*"], "topics": TOPICS, "events": false}),
    ] {
        wr.write_all(format!("{cmd}\n").as_bytes()).await?;
    }
    state.connected = true;
    sink(Update::Smetrics(state.clone()));
    let mut lines = BufReader::new(rd).lines();
    // Updates arrive in bursts (one per topic); coalesce them so the bar repaints once.
    let mut dirty = false;
    loop {
        let quiet = if dirty { Duration::from_millis(100) } else { Duration::from_secs(3600) };
        let next = tokio::select! {
            r = tokio::time::timeout(quiet, lines.next_line()) => match r {
                Ok(r) => r?,
                Err(_) => {
                    if dirty {
                        sink(Update::Smetrics(state.clone()));
                        dirty = false;
                    }
                    continue;
                }
            },
            Some(cmd) = cmds.recv() => {
                wr.write_all(format!("{cmd}\n").as_bytes()).await?;
                continue;
            }
        };
        let Some(line) = next else { return Ok(()) };
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            dirty |= state.apply(&v);
        }
    }
}

pub(crate) async fn run(sink: Sink, mut cmds: tokio::sync::mpsc::UnboundedReceiver<Value>) {
    let mut state = Smetrics::default();
    let mut backoff = Duration::from_secs(2);
    loop {
        match session(&sink, &mut state, &mut cmds).await {
            Ok(()) => backoff = Duration::from_secs(2),
            Err(e) => log::debug!("smetrics: {e}"),
        }
        if state.connected {
            state.connected = false;
            sink(Update::Smetrics(state.clone()));
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_messages() {
        let mut s = Smetrics { connected: true, ..Default::default() };
        assert!(s.apply(&json!({"type": "servers", "servers": [
            {"name": "a", "addr": "x:1", "status": "connected", "alerts": 2, "max_severity": "warning"},
            {"name": "b", "addr": "y:1", "status": "inactive"}
        ], "network": {"ssid": "home", "wired": false}})));
        assert_eq!(s.alert_count(), 2);
        assert_eq!(s.health(), Health::Warn);
        assert_eq!(s.ssid.as_deref(), Some("home"));

        s.apply(&json!({"type": "update", "server": "a", "topic": "alerts", "data": []}));
        assert_eq!(s.alert_count(), 0);
        assert_eq!(s.health(), Health::Ok);

        s.apply(&json!({"type": "update", "server": "a", "topic": "alerts", "data": [{"severity": "critical"}, {"severity": "info"}]}));
        assert_eq!(s.max_severity(), Some("critical"));

        s.apply(&json!({"type": "status", "server": "a", "status": "inactive"}));
        assert_eq!(s.health(), Health::Hidden);
        assert!(!s.apply(&json!({"type": "event"})));
    }

    #[test]
    fn intel_is_a_flag() {
        let mut s = Smetrics { connected: true, ..Default::default() };
        s.apply(&json!({"type": "state", "server": "a", "status": "connected", "topics": {"cpu": {}, "intel": {"totals": {}}}}));
        assert!(s.servers[0].intel);
        assert!(!s.servers[0].topics.contains_key("intel"));
        assert!(!s.apply(&json!({"type": "update", "server": "a", "topic": "intel", "data": {"x": 1}})));
        assert!(s.apply(&json!({"type": "update", "server": "a", "topic": "intel", "data": null})));
        assert!(!s.servers[0].intel);
    }

    #[test]
    fn unreachable_is_warning() {
        let mut s = Smetrics { connected: true, ..Default::default() };
        s.apply(&json!({"type": "servers", "servers": [{"name": "a", "status": "disconnected"}]}));
        assert_eq!(s.health(), Health::Warn);
        assert_eq!(s.health_severity(), "warning");
        assert_eq!(Smetrics::default().health(), Health::Down);
    }
}
