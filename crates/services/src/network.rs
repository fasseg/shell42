//! NetworkManager over D-Bus: link type for the bar icon, active connections and the VPN badge.
//! Replaces the QML `nmcli monitor` process: NM's own signals drive a debounced re-read.

use crate::runtime::{Sink, Update, next_burst};
use std::time::Duration;
use zbus::proxy::CacheProperties;
use zbus::OwnedObjectPath;
use zbus::{Connection, MatchRule, MessageStream, proxy};

#[proxy(
    interface = "org.freedesktop.NetworkManager",
    default_service = "org.freedesktop.NetworkManager",
    default_path = "/org/freedesktop/NetworkManager"
)]
trait NetworkManager {
    #[zbus(property)]
    fn active_connections(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    #[zbus(property)]
    fn primary_connection_type(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
}

#[proxy(
    interface = "org.freedesktop.NetworkManager.Settings",
    default_service = "org.freedesktop.NetworkManager",
    default_path = "/org/freedesktop/NetworkManager/Settings"
)]
trait Settings {
    fn list_connections(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
}

type ConnSettings = std::collections::HashMap<String, std::collections::HashMap<String, zbus::OwnedVariant>>;

#[proxy(interface = "org.freedesktop.NetworkManager.Settings.Connection", default_service = "org.freedesktop.NetworkManager")]
trait SettingsConnection {
    fn get_settings(&self) -> zbus::Result<ConnSettings>;
}

#[proxy(interface = "org.freedesktop.NetworkManager.Device", default_service = "org.freedesktop.NetworkManager")]
trait Device {
    #[zbus(property)]
    fn interface(&self) -> zbus::Result<String>;
}

#[proxy(
    interface = "org.freedesktop.NetworkManager.Connection.Active",
    default_service = "org.freedesktop.NetworkManager"
)]
trait Active {
    #[zbus(property)]
    fn id(&self) -> zbus::Result<String>;
    #[zbus(property, name = "Type")]
    fn kind(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn vpn(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn uuid(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
}

/// A saved connection profile.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedConn {
    pub id: String,
    pub uuid: String,
    pub kind: String,
}

impl SavedConn {
    pub fn is_vpn(&self) -> bool {
        self.kind == "vpn" || self.kind == "wireguard"
    }
}

/// `nmcli` commands; profiles are addressed by UUID and passed as argv (no shell).
#[derive(Debug, Clone)]
pub enum NetCmd {
    Up { uuid: String },
    Down { uuid: String },
}

impl NetCmd {
    pub fn args(&self) -> Vec<String> {
        let (verb, uuid) = match self {
            Self::Up { uuid } => ("up", uuid),
            Self::Down { uuid } => ("down", uuid),
        };
        vec!["--wait".into(), "20".into(), "connection".into(), verb.into(), "uuid".into(), uuid.clone()]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveConn {
    pub id: String,
    pub uuid: String,
    /// First device's interface name.
    pub device: String,
    /// NM type, e.g. `802-11-wireless`, `802-3-ethernet`, `vpn`, `wireguard`.
    pub kind: String,
    pub vpn: bool,
    /// 2 = activated.
    pub state: u32,
}

impl ActiveConn {
    pub fn is_vpn(&self) -> bool {
        self.vpn || self.kind == "vpn" || self.kind == "wireguard"
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetState {
    /// NetworkManager is reachable.
    pub available: bool,
    pub primary_type: String,
    pub active: Vec<ActiveConn>,
    /// NM global state (70 = connected global).
    pub state: u32,
    /// Saved profiles, sorted by name.
    pub saved: Vec<SavedConn>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Wifi,
    Ethernet,
    None,
}

impl NetState {
    pub fn active_by_uuid(&self, uuid: &str) -> Option<&ActiveConn> {
        self.active.iter().find(|a| a.uuid == uuid)
    }

    pub fn vpn_active(&self) -> bool {
        self.active.iter().any(|c| c.is_vpn() && c.state == 2)
    }

    /// Link kind for the bar icon: the primary connection, else any active non-VPN link.
    pub fn link(&self) -> Link {
        let classify = |t: &str| {
            if t.contains("wireless") {
                Link::Wifi
            } else if t.contains("ethernet") {
                Link::Ethernet
            } else {
                Link::None
            }
        };
        match classify(&self.primary_type) {
            Link::None => self
                .active
                .iter()
                .filter(|c| !c.is_vpn() && c.state == 2)
                .map(|c| classify(&c.kind))
                .find(|l| *l != Link::None)
                .unwrap_or(Link::None),
            l => l,
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self.link() {
            Link::Wifi => "\u{f0928}",
            Link::Ethernet => "\u{f0200}",
            Link::None => "\u{f0c9b}",
        }
    }
}

async fn snapshot(conn: &Connection) -> zbus::Result<NetState> {
    let nm = NetworkManagerProxy::builder(conn).cache_properties(CacheProperties::No).build().await?;
    let mut st = NetState {
        available: true,
        primary_type: nm.primary_connection_type().await.unwrap_or_default(),
        state: nm.state().await.unwrap_or(0),
        active: Vec::new(),
        saved: Vec::new(),
    };
    for path in nm.active_connections().await.unwrap_or_default() {
        let Ok(a) = ActiveProxy::builder(conn).path(path).cache_properties(CacheProperties::No).build().await else {
            continue;
        };
        // A connection can vanish between listing and reading; skip it.
        let (Ok(id), Ok(kind)) = (a.id().await, a.kind().await) else { continue };
        let mut device = String::new();
        if let Some(d) = a.devices().await.unwrap_or_default().into_iter().next()
            && let Ok(dp) = DeviceProxy::builder(conn).path(d).cache_properties(CacheProperties::No).build().await
        {
            device = dp.interface().await.unwrap_or_default();
        }
        st.active.push(ActiveConn {
            id,
            uuid: a.uuid().await.unwrap_or_default(),
            device,
            kind,
            vpn: a.vpn().await.unwrap_or(false),
            state: a.state().await.unwrap_or(0),
        });
    }
    if let Ok(settings) = SettingsProxy::new(conn).await {
        for path in settings.list_connections().await.unwrap_or_default() {
            let Ok(c) = SettingsConnectionProxy::builder(conn).path(path).build().await else { continue };
            let Ok(cfg) = c.get_settings().await else { continue };
            let Some(sec) = cfg.get("connection") else { continue };
            let get = |k: &str| sec.get(k).and_then(|v| String::try_from(v.clone()).ok()).unwrap_or_default();
            let kind = get("type");
            // Loopback/bridges etc. are not user-facing.
            if kind == "loopback" || kind.is_empty() {
                continue;
            }
            st.saved.push(SavedConn { id: get("id"), uuid: get("uuid"), kind });
        }
    }
    st.saved.sort_by(|a, b| crate::sys::natural_cmp(&a.id.to_lowercase(), &b.id.to_lowercase()));
    Ok(st)
}

pub(crate) async fn run(sink: Sink) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.NetworkManager")
        .build()?;
    let mut stream = MessageStream::for_match_rule(rule, &conn, None).await?;
    let mut last = None;
    loop {
        let st = match snapshot(&conn).await {
            Ok(st) => st,
            Err(e) => {
                sink(Update::Network(NetState::default()));
                return Err(e);
            }
        };
        if last.as_ref() != Some(&st) {
            sink(Update::Network(st.clone()));
            last = Some(st);
        }
        if !next_burst(&mut stream, Duration::from_millis(400)).await {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(kind: &str, vpn: bool) -> ActiveConn {
        ActiveConn { id: "x".into(), uuid: String::new(), device: String::new(), kind: kind.into(), vpn, state: 2 }
    }

    #[test]
    fn link_and_vpn() {
        let mut s = NetState { available: true, primary_type: "802-3-ethernet".into(), ..Default::default() };
        assert_eq!(s.link(), Link::Ethernet);
        assert!(!s.vpn_active());
        s.primary_type = "vpn".into();
        s.active = vec![conn("802-11-wireless", false), conn("wireguard", false)];
        assert_eq!(s.link(), Link::Wifi);
        assert!(s.vpn_active());
        assert_eq!(NetState::default().link(), Link::None);
    }
}
