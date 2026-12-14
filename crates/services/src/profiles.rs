//! power-profiles-daemon (`org.freedesktop.UPower.PowerProfiles`). When the daemon isn't there,
//! `available` stays false and the UI hides the feature; its appearance is picked up later.

use crate::runtime::{Sink, Update, next_burst};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::time::Duration;
use zbus::{Connection, MatchRule, MessageStream, OwnedVariant};

const NAME: &str = "org.freedesktop.UPower.PowerProfiles";
const PATH: &str = "/org/freedesktop/UPower/PowerProfiles";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Profiles {
    pub available: bool,
    pub active: String,
    /// e.g. `power-saver`, `balanced`, `performance`.
    pub profiles: Vec<String>,
}

impl Profiles {
    pub fn glyph(name: &str) -> &'static str {
        match name {
            "power-saver" => "\u{f032a}",
            "performance" => "\u{f04c5}",
            _ => "\u{f05d1}",
        }
    }
}

async fn props(conn: &Connection) -> zbus::Result<Profiles> {
    let p = zbus::fdo::PropertiesProxy::builder(conn).destination(NAME).path(PATH).build().await?;
    let all = p.get_all(zbus::names::InterfaceName::from_static_str_unchecked(NAME)).await?;
    let active = all.get("ActiveProfile").and_then(|v| String::try_from(v.clone()).ok()).unwrap_or_default();
    let list: Vec<HashMap<String, OwnedVariant>> =
        all.get("Profiles").and_then(|v| Vec::try_from(v.clone()).ok()).unwrap_or_default();
    let profiles = list.iter().filter_map(|m| m.get("Profile").and_then(|v| String::try_from(v.clone()).ok())).collect();
    Ok(Profiles { available: true, active, profiles })
}

pub(crate) async fn run(sink: Sink) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    let mut owners = dbus.receive_name_owner_changed_with_args(&[(0, NAME)]).await?;
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(NAME).path(PATH).build()?;
    let mut stream = MessageStream::for_match_rule(rule, &conn, None).await?;
    loop {
        // Not activatable on this system → wait for the daemon to show up.
        let st = props(&conn).await.unwrap_or_default();
        let up = st.available;
        sink(Update::Profiles(st));
        if up {
            tokio::select! {
                more = next_burst(&mut stream, Duration::from_millis(200)) => if !more { return Ok(()) },
                o = owners.next() => if o.is_none() { return Ok(()) },
            }
        } else if owners.next().await.is_none() {
            return Ok(());
        }
    }
}

pub(crate) async fn set(name: &str) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let p = zbus::fdo::PropertiesProxy::builder(&conn).destination(NAME).path(PATH).build().await?;
    p.set(zbus::names::InterfaceName::from_static_str_unchecked(NAME), "ActiveProfile", &zbus::Variant::from(name)).await?;
    Ok(())
}
