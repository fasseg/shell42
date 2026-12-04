//! NetworkManager over D-Bus: link type, active connections, saved profiles and (while the
//! popup watches) Wi-Fi access points. NM's own signals drive a debounced re-read.

use crate::runtime::{Sink, Update};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use zbus::proxy::CacheProperties;
use zbus::{Connection, MatchRule, MessageStream, ObjectPath, OwnedObjectPath, OwnedVariant, Variant, proxy};

const NM: &str = "org.freedesktop.NetworkManager";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const AP_PREFIX: &str = "/org/freedesktop/NetworkManager/AccessPoint/";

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
    #[zbus(property)]
    fn wireless_enabled(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_wireless_enabled(&self, on: bool) -> zbus::Result<()>;
    fn get_devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn activate_connection(
        &self,
        connection: &ObjectPath<'_>,
        device: &ObjectPath<'_>,
        specific: &ObjectPath<'_>,
    ) -> zbus::Result<OwnedObjectPath>;
    fn add_and_activate_connection(
        &self,
        connection: HashMap<&str, HashMap<&str, Variant<'_>>>,
        device: &ObjectPath<'_>,
        specific: &ObjectPath<'_>,
    ) -> zbus::Result<(OwnedObjectPath, OwnedObjectPath)>;
    fn deactivate_connection(&self, active: &ObjectPath<'_>) -> zbus::Result<()>;
}

#[proxy(interface = "org.freedesktop.NetworkManager.Device.Wireless", default_service = "org.freedesktop.NetworkManager")]
trait Wireless {
    fn request_scan(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    fn get_all_access_points(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    #[zbus(property)]
    fn active_access_point(&self) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "org.freedesktop.NetworkManager.Settings",
    default_service = "org.freedesktop.NetworkManager",
    default_path = "/org/freedesktop/NetworkManager/Settings"
)]
trait Settings {
    fn list_connections(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn get_connection_by_uuid(&self, uuid: &str) -> zbus::Result<OwnedObjectPath>;
}

pub(crate) type ConnSettings = HashMap<String, HashMap<String, OwnedVariant>>;

#[proxy(interface = "org.freedesktop.NetworkManager.Settings.Connection", default_service = "org.freedesktop.NetworkManager")]
trait SettingsConnection {
    fn get_settings(&self) -> zbus::Result<ConnSettings>;
}

#[proxy(interface = "org.freedesktop.NetworkManager.Device", default_service = "org.freedesktop.NetworkManager")]
trait Device {
    #[zbus(property)]
    fn interface(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn device_type(&self) -> zbus::Result<u32>;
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
    /// Wi-Fi SSID (lossy UTF-8); empty for other kinds.
    pub ssid: String,
}

/// A visible Wi-Fi network (strongest AP per SSID).
#[derive(Debug, Clone, PartialEq)]
pub struct Ap {
    pub ssid: String,
    /// 0–100.
    pub strength: u8,
    pub secure: bool,
    /// 802.1X: joinable only through a saved profile.
    pub enterprise: bool,
    pub freq: u32,
    pub path: String,
    pub active: bool,
}

impl Ap {
    pub fn glyph(&self) -> &'static str {
        match (self.strength, self.secure) {
            (75.., false) => "\u{f0928}",
            (50..75, false) => "\u{f0925}",
            (25..50, false) => "\u{f0922}",
            (_, false) => "\u{f091f}",
            (75.., true) => "\u{f092a}",
            (50..75, true) => "\u{f0927}",
            (25..50, true) => "\u{f0924}",
            (_, true) => "\u{f0921}",
        }
    }
}

impl SavedConn {
    pub fn is_vpn(&self) -> bool {
        self.kind == "vpn" || self.kind == "wireguard"
    }
}

/// Changes, applied over D-Bus (secrets are asked for by the agent, never passed here).
#[derive(Debug, Clone)]
pub enum NetCmd {
    Up { uuid: String },
    Down { uuid: String },
    Wifi(bool),
    Scan,
    /// Creates a profile for a new network and activates it on the Wi-Fi device.
    Join { ssid: String, ap: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveConn {
    pub path: String,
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
    pub wifi_enabled: bool,
    /// Object path of the first Wi-Fi device; empty without one.
    pub wifi_device: String,
    /// Visible networks, only read while watched (popup open); active first, then by signal.
    pub aps: Vec<Ap>,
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

    /// Saved Wi-Fi profile for an SSID.
    pub fn saved_wifi(&self, ssid: &str) -> Option<&SavedConn> {
        self.saved.iter().find(|c| c.kind == "802-11-wireless" && c.ssid == ssid)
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

fn prop<T: TryFrom<OwnedVariant>>(m: &HashMap<String, OwnedVariant>, k: &str) -> Option<T> {
    m.get(k).and_then(|v| T::try_from(v.clone()).ok())
}

async fn props(conn: &Connection, path: &ObjectPath<'_>, iface: &'static str) -> zbus::Result<HashMap<String, OwnedVariant>> {
    let p = zbus::fdo::PropertiesProxy::builder(conn).destination(NM).path(path).cache_properties(CacheProperties::No).build().await?;
    Ok(p.get_all(zbus::names::InterfaceName::from_static_str_unchecked(iface)).await?)
}

async fn access_points(conn: &Connection, dev: &ObjectPath<'_>) -> zbus::Result<Vec<Ap>> {
    let w = WirelessProxy::builder(conn).path(dev).cache_properties(CacheProperties::No).build().await?;
    let active = w.active_access_point().await.map(|p| p.to_string()).unwrap_or_default();
    let mut best: HashMap<String, Ap> = HashMap::new();
    for path in w.get_all_access_points().await? {
        let Ok(p) = props(conn, &path, "org.freedesktop.NetworkManager.AccessPoint").await else { continue };
        let ssid: Vec<u8> = prop(&p, "Ssid").unwrap_or_default();
        if ssid.is_empty() {
            continue;
        }
        let flags: u32 = prop(&p, "Flags").unwrap_or(0);
        let sec: u32 = prop::<u32>(&p, "WpaFlags").unwrap_or(0) | prop::<u32>(&p, "RsnFlags").unwrap_or(0);
        let ap = Ap {
            ssid: String::from_utf8_lossy(&ssid).into_owned(),
            strength: prop(&p, "Strength").unwrap_or(0),
            secure: flags & 1 != 0 || sec != 0,
            enterprise: sec & 0x200 != 0,
            freq: prop(&p, "Frequency").unwrap_or(0),
            active: path.as_str() == active,
            path: path.to_string(),
        };
        match best.get_mut(&ap.ssid) {
            Some(b) if b.active || (!ap.active && b.strength >= ap.strength) => {}
            _ => {
                best.insert(ap.ssid.clone(), ap);
            }
        }
    }
    let mut v: Vec<Ap> = best.into_values().collect();
    v.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)).then_with(|| a.ssid.cmp(&b.ssid)));
    Ok(v)
}

async fn snapshot(conn: &Connection, watch_aps: bool) -> zbus::Result<NetState> {
    let nm = NetworkManagerProxy::builder(conn).cache_properties(CacheProperties::No).build().await?;
    let mut st = NetState {
        available: true,
        primary_type: nm.primary_connection_type().await.unwrap_or_default(),
        state: nm.state().await.unwrap_or(0),
        wifi_enabled: nm.wireless_enabled().await.unwrap_or(false),
        ..Default::default()
    };
    for path in nm.active_connections().await.unwrap_or_default() {
        let Ok(a) = ActiveProxy::builder(conn).path(&path).cache_properties(CacheProperties::No).build().await else {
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
            path: path.to_string(),
            id,
            uuid: a.uuid().await.unwrap_or_default(),
            device,
            kind,
            vpn: a.vpn().await.unwrap_or(false),
            state: a.state().await.unwrap_or(0),
        });
    }
    for d in nm.get_devices().await.unwrap_or_default() {
        let Ok(dp) = DeviceProxy::builder(conn).path(&d).cache_properties(CacheProperties::No).build().await else { continue };
        if dp.device_type().await.unwrap_or(0) == 2 {
            st.wifi_device = d.to_string();
            break;
        }
    }
    if watch_aps && st.wifi_enabled && !st.wifi_device.is_empty() {
        let dev = ObjectPath::try_from(st.wifi_device.as_str())?;
        st.aps = access_points(conn, &dev).await.unwrap_or_default();
    }
    if let Ok(settings) = SettingsProxy::new(conn).await {
        for path in settings.list_connections().await.unwrap_or_default() {
            let Ok(c) = SettingsConnectionProxy::builder(conn).path(path).build().await else { continue };
            let Ok(cfg) = c.get_settings().await else { continue };
            let Some(sec) = cfg.get("connection") else { continue };
            let kind: String = prop(sec, "type").unwrap_or_default();
            // Loopback/bridges etc. are not user-facing.
            if kind == "loopback" || kind.is_empty() {
                continue;
            }
            let ssid: Vec<u8> = cfg.get("802-11-wireless").and_then(|w| prop(w, "ssid")).unwrap_or_default();
            st.saved.push(SavedConn {
                id: prop(sec, "id").unwrap_or_default(),
                uuid: prop(sec, "uuid").unwrap_or_default(),
                kind,
                ssid: String::from_utf8_lossy(&ssid).into_owned(),
            });
        }
    }
    st.saved.sort_by(|a, b| crate::sys::natural_cmp(&a.id.to_lowercase(), &b.id.to_lowercase()));
    Ok(st)
}

/// Whether the UI wants access points (popup open). Toggling wakes the service.
#[derive(Default)]
pub struct Watch {
    aps: AtomicBool,
    wake: tokio::sync::Notify,
}

impl Watch {
    pub fn set(&self, on: bool) {
        self.aps.store(on, Ordering::Relaxed);
        self.wake.notify_one();
    }

    fn on(&self) -> bool {
        self.aps.load(Ordering::Relaxed)
    }
}

/// Access point chatter (signal strength, scan results), ignored unless watched.
fn ap_noise(msg: &zbus::Message) -> bool {
    let h = msg.header();
    if h.path().is_some_and(|p| p.as_str().starts_with(AP_PREFIX)) || h.interface().is_some_and(|i| i.as_str() == WIRELESS) {
        return true;
    }
    h.member().is_some_and(|m| m.as_str() == "PropertiesChanged")
        && msg.body().deserialize::<(&str, HashMap<&str, Variant<'_>>, Vec<&str>)>().is_ok_and(|(i, ..)| i == WIRELESS)
}

/// Waits for a relevant change (or a watch toggle), then for 400 ms of quiet. False = stream ended.
async fn next_change(stream: &mut MessageStream, watch: &Watch) -> bool {
    loop {
        tokio::select! {
            m = stream.next() => match m {
                None => return false,
                Some(Ok(m)) if watch.on() || !ap_noise(&m) => break,
                _ => {}
            },
            _ = watch.wake.notified() => return true,
        }
    }
    loop {
        match tokio::time::timeout(Duration::from_millis(400), stream.next()).await {
            Ok(Some(_)) => {}
            Ok(None) => return false,
            Err(_) => return true,
        }
    }
}

pub(crate) async fn run(sink: Sink, watch: Arc<Watch>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(NM).build()?;
    let mut stream = MessageStream::for_match_rule(rule, &conn, None).await?;
    let mut last = None;
    loop {
        let st = match snapshot(&conn, watch.on()).await {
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
        if !next_change(&mut stream, &watch).await {
            return Ok(());
        }
    }
}

fn path(s: &str) -> zbus::Result<ObjectPath<'_>> {
    ObjectPath::try_from(s)
}

/// Applies one command. Activation returns once NM has accepted it; progress shows via signals.
pub(crate) async fn exec(conn: &Connection, cmd: NetCmd) -> zbus::Result<()> {
    let nm = NetworkManagerProxy::builder(conn).cache_properties(CacheProperties::No).build().await?;
    let root = ObjectPath::from_static_str_unchecked("/");
    match cmd {
        NetCmd::Up { uuid } => {
            let c = SettingsProxy::new(conn).await?.get_connection_by_uuid(&uuid).await?;
            nm.activate_connection(&c, &root, &root).await?;
        }
        NetCmd::Down { uuid } => {
            for a in nm.active_connections().await? {
                let ap = ActiveProxy::builder(conn).path(&a).cache_properties(CacheProperties::No).build().await?;
                if ap.uuid().await.ok().as_deref() == Some(uuid.as_str()) {
                    nm.deactivate_connection(&a).await?;
                }
            }
        }
        NetCmd::Wifi(on) => nm.set_wireless_enabled(on).await?,
        NetCmd::Scan => {
            for d in nm.get_devices().await? {
                let dp = DeviceProxy::builder(conn).path(&d).cache_properties(CacheProperties::No).build().await?;
                if dp.device_type().await.unwrap_or(0) == 2 {
                    let w = WirelessProxy::builder(conn).path(&d).build().await?;
                    // NM rate-limits scans and errors while one runs; that's fine.
                    if let Err(e) = w.request_scan(HashMap::new()).await {
                        log::debug!("scan: {e}");
                    }
                }
            }
        }
        NetCmd::Join { ssid, ap } => {
            let ap = path(&ap)?;
            if !ap.as_str().starts_with(AP_PREFIX) {
                return Err(zbus::Error::Failure("bad access point path".into()));
            }
            let mut dev = None;
            for d in nm.get_devices().await? {
                let dp = DeviceProxy::builder(conn).path(&d).cache_properties(CacheProperties::No).build().await?;
                if dp.device_type().await.unwrap_or(0) == 2 {
                    dev = Some(d);
                    break;
                }
            }
            let dev = dev.ok_or_else(|| zbus::Error::Failure("no Wi-Fi device".into()))?;
            // NM completes security from the AP and asks our agent for the key.
            let settings = HashMap::from([
                ("connection", HashMap::from([("id", Variant::from(ssid.as_str())), ("type", Variant::from("802-11-wireless"))])),
                ("802-11-wireless", HashMap::from([("ssid", Variant::from(ssid.as_bytes()))])),
            ]);
            nm.add_and_activate_connection(settings, &dev, &ap).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(kind: &str, vpn: bool) -> ActiveConn {
        ActiveConn { path: String::new(), id: "x".into(), uuid: String::new(), device: String::new(), kind: kind.into(), vpn, state: 2 }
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
