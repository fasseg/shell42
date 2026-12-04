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
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveConn {
    pub id: String,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Wifi,
    Ethernet,
    None,
}

impl NetState {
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
    };
    for path in nm.active_connections().await.unwrap_or_default() {
        let Ok(a) = ActiveProxy::builder(conn).path(path).cache_properties(CacheProperties::No).build().await else {
            continue;
        };
        // A connection can vanish between listing and reading; skip it.
        let (Ok(id), Ok(kind)) = (a.id().await, a.kind().await) else { continue };
        st.active.push(ActiveConn { id, kind, vpn: a.vpn().await.unwrap_or(false), state: a.state().await.unwrap_or(0) });
    }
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
        ActiveConn { id: "x".into(), kind: kind.into(), vpn, state: 2 }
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
