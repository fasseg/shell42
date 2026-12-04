//! BlueZ over D-Bus: adapter power/discovery and devices for the bar icon and popup.
//! One `GetManagedObjects` per snapshot; BlueZ signals drive a debounced re-read.

use crate::runtime::{Sink, Update, next_burst};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::sync::mpsc::UnboundedReceiver;
use zbus::fdo::{ManagedObjects, ObjectManagerProxy};
use zbus::proxy::CacheProperties;
use zbus::{Connection, MatchRule, MessageStream, ObjectPath, OwnedVariant, proxy};

const SERVICE: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";

#[proxy(interface = "org.bluez.Adapter1", default_service = "org.bluez")]
trait Adapter1 {
    fn start_discovery(&self) -> zbus::Result<()>;
    fn stop_discovery(&self) -> zbus::Result<()>;
    fn remove_device(&self, device: &ObjectPath<'_>) -> zbus::Result<()>;
    #[zbus(property)]
    fn set_powered(&self, value: bool) -> zbus::Result<()>;
}

#[proxy(interface = "org.bluez.Device1", default_service = "org.bluez")]
trait Device1 {
    fn connect(&self) -> zbus::Result<()>;
    fn disconnect(&self) -> zbus::Result<()>;
    fn pair(&self) -> zbus::Result<()>;
    #[zbus(property)]
    fn set_trusted(&self, value: bool) -> zbus::Result<()>;
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BtDevice {
    /// D-Bus object path, e.g. `/org/bluez/hci0/dev_AA_BB_…`.
    pub path: String,
    pub address: String,
    /// Alias, else Name, else address.
    pub name: String,
    /// BlueZ icon name, e.g. `audio-headset`.
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
    pub trusted: bool,
    /// `org.bluez.Battery1.Percentage`.
    pub battery: Option<u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BtState {
    /// An adapter exists.
    pub available: bool,
    /// Object path of the first adapter.
    pub adapter: String,
    pub powered: bool,
    pub discovering: bool,
    /// Connected first, then paired, then by name.
    pub devices: Vec<BtDevice>,
}

impl BtState {
    pub fn glyph(&self) -> &'static str {
        if !self.available || !self.powered {
            "\u{f00b2}"
        } else if self.devices.iter().any(|d| d.connected) {
            "\u{f00b1}"
        } else {
            "\u{f00af}"
        }
    }

    fn sort(&mut self) {
        self.devices.sort_by(|a, b| {
            b.connected
                .cmp(&a.connected)
                .then(b.paired.cmp(&a.paired))
                .then_with(|| crate::sys::natural_cmp(&a.name.to_lowercase(), &b.name.to_lowercase()))
        });
    }
}

/// Adapter/device actions; device paths must belong to the current adapter.
#[derive(Debug, Clone, PartialEq)]
pub enum BtCmd {
    Power(bool),
    Discover(bool),
    Connect(String),
    Disconnect(String),
    Pair(String),
    Remove(String),
}

type Props = HashMap<String, OwnedVariant>;

fn get_bool(p: &Props, k: &str) -> bool {
    p.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

fn get_str(p: &Props, k: &str) -> Option<String> {
    p.get(k).and_then(|v| <&str>::try_from(v).ok()).map(str::to_owned)
}

fn parse(objs: &ManagedObjects) -> BtState {
    let mut adapters: Vec<(&str, &Props)> = objs
        .iter()
        .filter_map(|(path, ifs)| ifs.iter().find(|(i, _)| i.as_str() == ADAPTER).map(|(_, p)| (path.as_str(), p)))
        .collect();
    adapters.sort_by(|a, b| crate::sys::natural_cmp(a.0, b.0));
    let Some(&(adapter, props)) = adapters.first() else { return BtState::default() };
    let mut st = BtState {
        available: true,
        adapter: adapter.to_owned(),
        powered: get_bool(props, "Powered"),
        discovering: get_bool(props, "Discovering"),
        devices: Vec::new(),
    };
    let prefix = format!("{adapter}/");
    for (path, ifs) in objs {
        if !path.as_str().starts_with(&prefix) {
            continue;
        }
        let mut dev = None;
        let mut bat = None;
        for (i, p) in ifs {
            match i.as_str() {
                DEVICE => dev = Some(p),
                BATTERY => bat = p.get("Percentage").and_then(|v| u8::try_from(v).ok()),
                _ => {}
            }
        }
        let Some(p) = dev else { continue };
        let paired = get_bool(p, "Paired");
        let name = get_str(p, "Name");
        // Unnamed, unpaired scan noise.
        if !paired && name.is_none() {
            continue;
        }
        let address = get_str(p, "Address").unwrap_or_default();
        let name = get_str(p, "Alias").or(name).filter(|s| !s.is_empty()).unwrap_or_else(|| address.clone());
        st.devices.push(BtDevice {
            path: path.to_string(),
            address,
            name,
            icon: get_str(p, "Icon").unwrap_or_default(),
            paired,
            connected: get_bool(p, "Connected"),
            trusted: get_bool(p, "Trusted"),
            battery: bat,
        });
    }
    st.sort();
    st
}

async fn snapshot(conn: &Connection) -> zbus::Result<BtState> {
    let om = ObjectManagerProxy::builder(conn)
        .destination(SERVICE)
        .path("/")
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    Ok(parse(&om.get_managed_objects().await?))
}

/// True for BlueZ errors that mean "already in that state".
fn benign(e: &zbus::Error) -> bool {
    match e {
        zbus::Error::MethodError(name, desc, _) => {
            matches!(
                name.as_str().strip_prefix("org.bluez.Error."),
                Some("InProgress" | "AlreadyExists" | "AlreadyConnected")
            ) || desc.as_deref().is_some_and(|d| d.contains("already") || d.contains("No discovery started"))
        }
        _ => false,
    }
}

async fn device<'a>(conn: &Connection, adapter: &str, path: &'a str) -> zbus::Result<Device1Proxy<'a>> {
    if adapter.is_empty() || !path.starts_with(&format!("{adapter}/")) {
        return Err(zbus::Error::Failure(format!("{path}: not a device of adapter {adapter:?}")));
    }
    Device1Proxy::builder(conn).path(path).cache_properties(CacheProperties::No).build().await
}

async fn adapter_proxy<'a>(conn: &Connection, adapter: &'a str) -> zbus::Result<Adapter1Proxy<'a>> {
    if adapter.is_empty() {
        return Err(zbus::Error::Failure("no adapter".into()));
    }
    Adapter1Proxy::builder(conn).path(adapter).cache_properties(CacheProperties::No).build().await
}

async fn exec(conn: &Connection, adapter: &str, cmd: &BtCmd) -> zbus::Result<()> {
    let ok = |r: zbus::Result<()>| match r {
        Err(e) if !benign(&e) => Err(e),
        _ => Ok(()),
    };
    match cmd {
        BtCmd::Power(on) => adapter_proxy(conn, adapter).await?.set_powered(*on).await,
        BtCmd::Discover(true) => ok(adapter_proxy(conn, adapter).await?.start_discovery().await),
        BtCmd::Discover(false) => ok(adapter_proxy(conn, adapter).await?.stop_discovery().await),
        BtCmd::Connect(p) => ok(device(conn, adapter, p).await?.connect().await),
        BtCmd::Disconnect(p) => device(conn, adapter, p).await?.disconnect().await,
        BtCmd::Pair(p) => {
            let d = device(conn, adapter, p).await?;
            ok(d.pair().await)?;
            d.set_trusted(true).await?;
            ok(d.connect().await)
        }
        BtCmd::Remove(p) => {
            // Validates the path.
            device(conn, adapter, p).await?;
            adapter_proxy(conn, adapter).await?.remove_device(&ObjectPath::try_from(p.as_str())?).await
        }
    }
}

pub(crate) async fn run(sink: Sink, cmds: Arc<Mutex<UnboundedReceiver<BtCmd>>>) -> zbus::Result<()> {
    let mut cmds = cmds.lock().await;
    let conn = Connection::system().await?;
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(SERVICE).build()?;
    let mut stream = MessageStream::for_match_rule(rule, &conn, None).await?;
    let mut last: Option<BtState> = None;
    let mut open = true;
    loop {
        let st = match snapshot(&conn).await {
            Ok(st) => st,
            Err(e) => {
                sink(Update::Bluetooth(BtState::default()));
                return Err(e);
            }
        };
        if last.as_ref() != Some(&st) {
            sink(Update::Bluetooth(st.clone()));
        }
        let adapter = st.adapter.clone();
        last = Some(st);
        // A command interrupts a pending burst; re-reading afterwards covers that.
        tokio::select! {
            more = next_burst(&mut stream, Duration::from_millis(300)) => if !more { return Ok(()) },
            cmd = cmds.recv(), if open => match cmd {
                Some(cmd) => {
                    let conn = conn.clone();
                    tokio::spawn(async move {
                        if let Err(e) = exec(&conn, &adapter, &cmd).await {
                            log::warn!("bluetooth {cmd:?}: {e}");
                        }
                    });
                }
                None => open = false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, paired: bool, connected: bool) -> BtDevice {
        BtDevice { name: name.into(), paired, connected, ..Default::default() }
    }

    #[test]
    fn order_and_glyph() {
        let mut s = BtState {
            available: true,
            powered: true,
            devices: vec![
                dev("zeta", false, false),
                dev("Pad 10", true, false),
                dev("pad 2", true, false),
                dev("Mouse", true, true),
                dev("alpha", false, false),
            ],
            ..Default::default()
        };
        s.sort();
        let names: Vec<&str> = s.devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Mouse", "pad 2", "Pad 10", "alpha", "zeta"]);
        assert_eq!(s.glyph(), "\u{f00b1}");
        s.devices.retain(|d| !d.connected);
        assert_eq!(s.glyph(), "\u{f00af}");
        s.powered = false;
        assert_eq!(s.glyph(), "\u{f00b2}");
        assert_eq!(BtState::default().glyph(), "\u{f00b2}");
    }
}
