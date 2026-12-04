//! NetworkManager secret agent: VPN and Wi-Fi passwords are asked for in-shell and handed to NM
//! over D-Bus only — never written to files, argv or logs. Calls are only accepted from NM's
//! current unique name.

use crate::network::ConnSettings;
use crate::runtime::{Sink, Update};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use zbus::message::{Header, Type};
use zbus::{Connection, MessageStream, OwnedObjectPath, Variant};

const NM: &str = "org.freedesktop.NetworkManager";
const PATH: &str = "/org/freedesktop/NetworkManager/SecretAgent";
const IFACE: &str = "org.freedesktop.NetworkManager.SecretAgent";
const ERR: &str = "org.freedesktop.NetworkManager.SecretAgent";
const ALLOW_INTERACTION: u32 = 0x1;
const REQUEST_NEW: u32 = 0x2;
const CAP_VPN_HINTS: u32 = 0x1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Vpn,
    Wifi,
    /// 802.1X (enterprise Wi-Fi / wired).
    Eap,
}

/// A prompt for the UI. The answer goes back through [`Pending::answer`].
#[derive(Debug, Clone, PartialEq)]
pub struct SecretRequest {
    pub id: u64,
    /// Connection name.
    pub name: String,
    pub kind: SecretKind,
    /// NM asks again: the previous secret was wrong.
    pub retry: bool,
}

pub use zeroize::Zeroizing;
pub type Secret = Zeroizing<String>;

struct Waiting {
    conn: String,
    setting: String,
    tx: tokio::sync::oneshot::Sender<Option<Secret>>,
}

/// Requests waiting for the user.
#[derive(Default)]
pub struct Pending {
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, Waiting>>,
}

impl Pending {
    /// `None` = the user cancelled.
    pub fn answer(&self, id: u64, secret: Option<Secret>) {
        if let Some(w) = self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) {
            let _ = w.tx.send(secret);
        }
    }

    fn add(&self, conn: String, setting: String) -> (u64, tokio::sync::oneshot::Receiver<Option<Secret>>) {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.waiting.lock().unwrap_or_else(|e| e.into_inner()).insert(id, Waiting { conn, setting, tx });
        (id, rx)
    }

    /// Drops matching requests (their senders close); returns their ids.
    fn cancel(&self, conn: &str, setting: &str) -> Vec<u64> {
        let mut w = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<u64> = w.iter().filter(|(_, v)| v.conn == conn && v.setting == setting).map(|(k, _)| *k).collect();
        for id in &ids {
            w.remove(id);
        }
        ids
    }
}

fn kind_of(setting: &str) -> Option<SecretKind> {
    match setting {
        "vpn" => Some(SecretKind::Vpn),
        "802-11-wireless-security" => Some(SecretKind::Wifi),
        "802-1x" => Some(SecretKind::Eap),
        _ => None,
    }
}

fn str_of(c: &ConnSettings, sec: &str, key: &str) -> Option<String> {
    c.get(sec).and_then(|s| s.get(key)).and_then(|v| String::try_from(v.clone()).ok())
}

/// The secret's key within its setting.
fn secret_key(kind: SecretKind, c: &ConnSettings, hints: &[String]) -> String {
    match kind {
        SecretKind::Vpn => {
            hints.iter().find(|h| !h.starts_with("x-vpn-message:")).cloned().unwrap_or_else(|| "password".into())
        }
        SecretKind::Wifi => match str_of(c, "802-11-wireless-security", "key-mgmt").as_deref() {
            Some("none") => "wep-key0".into(),
            _ => "psk".into(),
        },
        SecretKind::Eap => "password".into(),
    }
}

async fn reply_err(conn: &Connection, h: &Header<'_>, name: &str, msg: &str) {
    if let Err(e) = conn.reply_error(h, format!("{ERR}.{name}").as_str(), &msg).await {
        log::warn!("secret agent reply: {e}");
    }
}

async fn get_secrets(conn: Connection, msg: zbus::Message, sink: Sink, pending: Arc<Pending>) {
    let h = msg.header();
    type Args = (ConnSettings, OwnedObjectPath, String, Vec<String>, u32);
    let Ok((settings, path, setting, hints, flags)) = msg.body().deserialize::<Args>() else {
        return reply_err(&conn, &h, "InvalidConnection", "bad arguments").await;
    };
    let Some(kind) = kind_of(&setting) else {
        return reply_err(&conn, &h, "NoSecrets", "unsupported setting").await;
    };
    if flags & ALLOW_INTERACTION == 0 {
        return reply_err(&conn, &h, "NoSecrets", "no stored secrets").await;
    }
    let name = str_of(&settings, "connection", "id").unwrap_or_default();
    let key = secret_key(kind, &settings, &hints);
    let (id, rx) = pending.add(path.to_string(), setting.clone());
    sink(Update::Secret(SecretRequest { id, name, kind, retry: flags & REQUEST_NEW != 0 }));
    match rx.await {
        Ok(Some(secret)) => {
            let inner: HashMap<&str, Variant<'_>> = match kind {
                SecretKind::Vpn => HashMap::from([("secrets", Variant::from(HashMap::from([(key.as_str(), secret.as_str())])))]),
                _ => HashMap::from([(key.as_str(), Variant::from(secret.as_str()))]),
            };
            let body = HashMap::from([(setting.as_str(), inner)]);
            if let Err(e) = conn.reply(&h, &body).await {
                log::warn!("secret agent reply: {e}");
            }
        }
        Ok(None) => reply_err(&conn, &h, "UserCanceled", "cancelled").await,
        Err(_) => {
            sink(Update::SecretDone(id));
            reply_err(&conn, &h, "AgentCanceled", "cancelled by NetworkManager").await;
        }
    }
}

async fn register(conn: &Connection) -> zbus::Result<()> {
    conn.call_method(
        Some(NM),
        "/org/freedesktop/NetworkManager/AgentManager",
        Some("org.freedesktop.NetworkManager.AgentManager"),
        "RegisterWithCapabilities",
        &("de.mid.shell42", CAP_VPN_HINTS),
    )
    .await?;
    log::info!("secret agent registered");
    Ok(())
}

async fn handle(conn: &Connection, msg: zbus::Message, nm: Option<&str>, sink: &Sink, pending: &Arc<Pending>) {
    let h = msg.header();
    if h.message_type() != Type::MethodCall || h.path().is_none_or(|p| p.as_str() != PATH) {
        return;
    }
    if nm.is_none() || h.sender().map(|s| s.as_str()) != nm {
        return reply_err(conn, &h, "PermissionDenied", "only NetworkManager may call").await;
    }
    if h.interface().is_some_and(|i| i.as_str() != IFACE) {
        let _ = conn.reply_error(&h, "org.freedesktop.DBus.Error.UnknownInterface", &"unknown interface").await;
        return;
    }
    match h.member().map(|m| m.as_str()) {
        Some("GetSecrets") => {
            tokio::spawn(get_secrets(conn.clone(), msg.clone(), sink.clone(), pending.clone()));
        }
        Some("CancelGetSecrets") => {
            if let Ok((path, setting)) = msg.body().deserialize::<(OwnedObjectPath, String)>() {
                for id in pending.cancel(path.as_str(), &setting) {
                    sink(Update::SecretDone(id));
                }
            }
            let _ = conn.reply(&h, &()).await;
        }
        // Secrets stay with NM's own storage; nothing to save here.
        Some("SaveSecrets" | "DeleteSecrets") => {
            let _ = conn.reply(&h, &()).await;
        }
        _ => {
            let _ = conn.reply_error(&h, "org.freedesktop.DBus.Error.UnknownMethod", &"unknown method").await;
        }
    }
}

/// Serves the agent; re-registers whenever NetworkManager (re)appears.
pub(crate) async fn run(sink: Sink, pending: Arc<Pending>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let mut calls = MessageStream::from(&conn);
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    let mut owners = dbus.receive_name_owner_changed_with_args(&[(0, NM)]).await?;
    let mut nm: Option<String> = dbus.get_name_owner(NM.try_into()?).await.ok().map(|o| o.to_string());
    if nm.is_some()
        && let Err(e) = register(&conn).await
    {
        log::warn!("secret agent: {e}");
    }
    loop {
        tokio::select! {
            m = calls.next() => match m {
                None => return Ok(()),
                Some(Ok(m)) => handle(&conn, m, nm.as_deref(), &sink, &pending).await,
                Some(Err(e)) => log::debug!("secret agent: {e}"),
            },
            s = owners.next() => {
                let Some(s) = s else { return Ok(()) };
                let Ok(a) = s.args() else { continue };
                nm = a.new_owner().as_ref().map(|o| o.to_string());
                if nm.is_some()
                    && let Err(e) = register(&conn).await
                {
                    log::warn!("secret agent: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::OwnedVariant;

    fn conn(km: &str) -> ConnSettings {
        HashMap::from([(
            "802-11-wireless-security".into(),
            HashMap::from([("key-mgmt".into(), OwnedVariant::try_from(Variant::from(km)).unwrap())]),
        )])
    }

    #[test]
    fn keys() {
        assert_eq!(secret_key(SecretKind::Wifi, &conn("wpa-psk"), &[]), "psk");
        assert_eq!(secret_key(SecretKind::Wifi, &conn("none"), &[]), "wep-key0");
        let hints = vec!["x-vpn-message:Hi".to_owned(), "password".to_owned()];
        assert_eq!(secret_key(SecretKind::Vpn, &ConnSettings::new(), &hints), "password");
        assert_eq!(secret_key(SecretKind::Vpn, &ConnSettings::new(), &["cert-pass".into()]), "cert-pass");
        assert_eq!(kind_of("802-1x"), Some(SecretKind::Eap));
    }

    #[test]
    fn cancel_drops_waiters() {
        let p = Pending::default();
        let (a, mut rx) = p.add("/c/1".into(), "vpn".into());
        let (b, _) = p.add("/c/2".into(), "vpn".into());
        assert_eq!(p.cancel("/c/1", "vpn"), vec![a]);
        assert!(rx.try_recv().is_err());
        p.answer(b, Some(Zeroizing::new("x".into())));
        assert!(p.waiting.lock().unwrap().is_empty());
    }
}
