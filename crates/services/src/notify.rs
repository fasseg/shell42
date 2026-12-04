//! freedesktop Notifications server (spec 1.2) on the session bus. Each `Notify` becomes an
//! `Update::Notify`; the UI owns display, expiry and history and reports back via [`Notifier`].

use crate::runtime::{Sink, Update};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use zbus::fdo::{DBusProxy, RequestNameFlags, RequestNameReply};
use zbus::object_server::SignalEmitter;
use zbus::{Connection, OwnedVariant, Variant};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const MAX_SIDE: usize = 128;

/// Straight-alpha RGBA8, tightly packed, at most 128 px on the larger side.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Notif {
    pub id: u32,
    pub app_name: String,
    /// Icon name or file path (app_icon, else hint "image-path", else desktop-entry).
    pub icon: String,
    pub summary: String,
    /// Plain text: markup stripped, entities decoded.
    pub body: String,
    /// (key, label) pairs; "default" key = click action.
    pub actions: Vec<(String, String)>,
    pub urgency: Urgency,
    /// From hint image-data / image_data / icon_data.
    #[serde(skip)]
    pub image: Option<Image>,
    pub desktop_entry: String,
    /// expire_timeout as sent: -1 server default, 0 never, >0 ms.
    pub timeout_ms: i32,
    pub transient: bool,
    pub resident: bool,
    /// Unix seconds.
    pub time: i64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
}

#[derive(Default)]
struct Inner {
    conn: Mutex<Option<Connection>>,
    /// Last id handed out; survives service restarts so ids don't collide.
    last: AtomicU32,
}

/// Emits signals back to clients. Cheap to clone; no-op until the server runs.
#[derive(Clone)]
pub struct Notifier {
    rt: tokio::runtime::Handle,
    inner: Arc<Inner>,
}

impl Notifier {
    pub(crate) fn new(rt: tokio::runtime::Handle) -> Self {
        Self { rt, inner: Arc::default() }
    }

    /// Emits NotificationClosed.
    pub fn closed(&self, id: u32, reason: CloseReason) {
        self.emit(move |e| async move { e.notification_closed(id, reason as u32).await });
    }

    /// Emits ActionInvoked.
    pub fn action(&self, id: u32, key: &str) {
        let key = key.to_owned();
        self.emit(move |e| async move { e.action_invoked(id, &key).await });
    }

    fn emit<F, Fut>(&self, f: F)
    where
        F: FnOnce(SignalEmitter<'static>) -> Fut + Send + 'static,
        Fut: Future<Output = zbus::Result<()>> + Send,
    {
        let Some(conn) = self.inner.conn.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
        self.rt.spawn(async move {
            let r = match SignalEmitter::new(&conn, PATH) {
                Ok(e) => f(e).await,
                Err(e) => Err(e),
            };
            if let Err(e) = r {
                log::warn!("notifications: signal: {e}");
            }
        });
    }

    fn set(&self, conn: Connection) {
        *self.inner.conn.lock().unwrap_or_else(|e| e.into_inner()) = Some(conn);
    }

    /// Next id: starts at 1, wraps, skips 0.
    fn next_id(&self) -> u32 {
        loop {
            let id = self.inner.last.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if id != 0 {
                return id;
            }
        }
    }
}

struct Server {
    sink: Sink,
    notifier: Notifier,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<String> {
        ["actions", "body", "body-markup", "body-hyperlinks", "icon-static", "persistence"].map(String::from).to_vec()
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedVariant>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id != 0 { replaces_id } else { self.notifier.next_id() };
        let raw = Raw { app_name, app_icon, summary, body, actions, hints, expire_timeout };
        (self.sink)(Update::Notify(build(id, raw, now())));
        id
    }

    async fn close_notification(&self, id: u32, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) -> zbus::fdo::Result<()> {
        (self.sink)(Update::NotifyClose(id));
        emitter.notification_closed(id, CloseReason::Closed as u32).await?;
        Ok(())
    }

    #[zbus(out_args("name", "vendor", "version", "spec_version"))]
    fn get_server_information(&self) -> (String, String, String, String) {
        ("shell42".into(), "mid".into(), env!("CARGO_PKG_VERSION").into(), "1.2".into())
    }

    #[zbus(signal)]
    async fn notification_closed(emitter: &SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(emitter: &SignalEmitter<'_>, id: u32, action_key: &str) -> zbus::Result<()>;
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Notify arguments as received.
struct Raw {
    app_name: String,
    app_icon: String,
    summary: String,
    body: String,
    actions: Vec<String>,
    hints: HashMap<String, OwnedVariant>,
    expire_timeout: i32,
}

fn build(id: u32, mut raw: Raw, time: i64) -> Notif {
    let h = &mut raw.hints;
    let desktop_entry = hint(h, &["desktop-entry"]).and_then(|v| String::try_from(v).ok()).unwrap_or_default();
    let image_path = hint(h, &["image-path", "image_path"]).and_then(|v| String::try_from(v).ok()).unwrap_or_default();
    let urgency = match hint(h, &["urgency"]).and_then(int) {
        Some(0) => Urgency::Low,
        Some(2) => Urgency::Critical,
        _ => Urgency::Normal,
    };
    let flag = |k: &str| hint(h, &[k]).and_then(int).is_some_and(|n| n != 0);
    let (transient, resident) = (flag("transient"), flag("resident"));
    let image = ["image-data", "image_data", "icon_data"].iter().find_map(|k| h.remove(*k)).and_then(image_hint);
    let icon = [raw.app_icon.as_str(), image_path.as_str(), desktop_entry.as_str()]
        .into_iter()
        .find(|s| !s.is_empty())
        .map(file_uri_path)
        .unwrap_or_default();
    let actions = raw.actions.as_chunks::<2>().0.iter().map(|[k, l]| (k.clone(), l.clone())).collect();
    Notif {
        id,
        app_name: raw.app_name,
        icon,
        summary: raw.summary,
        body: plain_text(&raw.body),
        actions,
        urgency,
        image,
        desktop_entry,
        timeout_ms: raw.expire_timeout,
        transient,
        resident,
        time,
    }
}

/// First present hint of `keys`.
fn hint<'a>(h: &'a HashMap<String, OwnedVariant>, keys: &[&str]) -> Option<&'a Variant<'a>> {
    keys.iter().find_map(|k| h.get(*k)).map(|v| unwrap(v))
}

/// Strips variant-in-variant wrapping some clients send.
fn unwrap<'a>(mut v: &'a Variant<'a>) -> &'a Variant<'a> {
    while let Variant::Variant(inner) = v {
        v = inner;
    }
    v
}

/// Any integer or bool as i64 (bool hints sometimes arrive as ints).
fn int(v: &Variant<'_>) -> Option<i64> {
    Some(match *v {
        Variant::Bool(b) => b as i64,
        Variant::U8(n) => n.into(),
        Variant::I16(n) => n.into(),
        Variant::U16(n) => n.into(),
        Variant::I32(n) => n.into(),
        Variant::U32(n) => n.into(),
        Variant::I64(n) => n,
        Variant::U64(n) => n.min(i64::MAX as u64) as i64,
        _ => return None,
    })
}

/// `file://` URIs become plain (percent-decoded) paths; names and paths pass through.
fn file_uri_path(s: &str) -> String {
    let Some(p) = s.strip_prefix("file://") else { return s.to_owned() };
    let b = p.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(hi), Some(lo)) = (b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn image_hint(v: OwnedVariant) -> Option<Image> {
    let mut v = Variant::from(v);
    while let Variant::Variant(inner) = v {
        v = *inner;
    }
    type Raw = (i32, i32, i32, bool, i32, i32, Vec<u8>);
    let (w, h, stride, alpha, bits, ch, data) = Raw::try_from(v).ok()?;
    image_from_raw(w, h, stride, alpha, bits, ch, &data)
}

/// Converts GdkPixbuf-style pixels (iiibiiay) to RGBA8, box-downscaled to fit 128 px.
fn image_from_raw(w: i32, h: i32, stride: i32, has_alpha: bool, bits: i32, ch: i32, data: &[u8]) -> Option<Image> {
    if bits != 8 || !(ch == 3 || ch == 4) || !(1..=4096).contains(&w) || !(1..=4096).contains(&h) || stride < 0 {
        return None;
    }
    let (w, h, stride, ch) = (w as usize, h as usize, stride as usize, ch as usize);
    let row = w * ch;
    if stride < row || stride * (h - 1) + row > data.len() {
        return None;
    }
    let alpha = ch == 4 && has_alpha;
    let m = w.max(h);
    let (nw, nh) = if m <= MAX_SIDE { (w, h) } else { ((w * MAX_SIDE / m).max(1), (h * MAX_SIDE / m).max(1)) };
    let mut rgba = Vec::with_capacity(nw * nh * 4);
    for dy in 0..nh {
        let (y0, y1) = (dy * h / nh, ((dy + 1) * h / nh).max(dy * h / nh + 1));
        for dx in 0..nw {
            let (x0, x1) = (dx * w / nw, ((dx + 1) * w / nw).max(dx * w / nw + 1));
            // Alpha-weighted box average, so transparent pixels don't darken edges.
            let (mut c, mut plain, mut sa, mut n) = ([0u64; 3], [0u64; 3], 0u64, 0u64);
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = &data[y * stride + x * ch..][..ch];
                    let a = if alpha { p[3] as u64 } else { 255 };
                    for i in 0..3 {
                        c[i] += p[i] as u64 * a;
                        plain[i] += p[i] as u64;
                    }
                    sa += a;
                    n += 1;
                }
            }
            // Fully transparent boxes keep their plain average.
            let (c, d) = if sa == 0 { (plain, n) } else { (c, sa) };
            rgba.extend(c.map(|ci| ((ci + d / 2) / d) as u8));
            rgba.push(((sa + n / 2) / n) as u8);
        }
    }
    Some(Image { width: nw as u32, height: nh as u32, rgba })
}

/// Body markup to plain text: tags dropped (`<br>` becomes a newline), entities decoded.
/// A `<` or `&` that doesn't start a tag or entity is kept.
pub fn plain_text(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(i) = rest.find(['<', '&']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let skip = if rest.starts_with('<') {
            tag(rest).map(|(n, br)| {
                if br {
                    out.push('\n');
                }
                n
            })
        } else {
            entity(rest).map(|(n, c)| {
                out.push(c);
                n
            })
        };
        match skip {
            Some(n) => rest = &rest[n..],
            None => {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Length of the tag at the start of `s`, and whether it's an opening `<br>`.
fn tag(s: &str) -> Option<(usize, bool)> {
    let first = s[1..].chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '/' || first == '!') {
        return None;
    }
    let end = s.find('>')?;
    let name: String = s[1..end].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    Some((end + 1, name.eq_ignore_ascii_case("br")))
}

/// Length of the entity at the start of `s` and its character.
fn entity(s: &str) -> Option<(usize, char)> {
    let end = s[..s.len().min(12)].find(';')?;
    let name = &s[1..end];
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse().ok()?,
            };
            char::from_u32(code)?
        }
    };
    Some((end + 1, c))
}

/// Serves the interface and queues for the bus name (another daemon may hold it).
pub(crate) async fn run(sink: Sink, notifier: Notifier) -> zbus::Result<()> {
    let server = Server { sink, notifier: notifier.clone() };
    let conn = zbus::connection::Builder::session().serve_at(PATH, server).build().await?;
    let dbus = DBusProxy::new(&conn).await?;
    let mut acquired = dbus.receive_name_acquired_with_args(&[(0, NAME)]).await?;
    let mut lost = dbus.receive_name_lost_with_args(&[(0, NAME)]).await?;
    notifier.set(conn.clone());
    let flags = RequestNameFlags::REPLACE_EXISTING | RequestNameFlags::ALLOW_REPLACEMENT;
    let mut owner = match conn.request_name_with_flags(NAME, flags).await? {
        RequestNameReply::InQueue => {
            log::warn!("notifications: name held by another daemon; waiting");
            false
        }
        _ => {
            log::info!("notifications: serving {NAME}");
            true
        }
    };
    loop {
        tokio::select! {
            s = acquired.next() => {
                if s.is_none() {
                    return Ok(());
                }
                if !owner {
                    log::info!("notifications: serving {NAME}");
                }
                owner = true;
            }
            s = lost.next() => {
                if s.is_none() {
                    return Ok(());
                }
                if owner {
                    log::warn!("notifications: {NAME} taken over by another daemon");
                }
                owner = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup() {
        assert_eq!(plain_text("<b>bold</b> &amp; <i>it</i>"), "bold & it");
        assert_eq!(plain_text("a<br>b<br/>c<BR />d"), "a\nb\nc\nd");
        assert_eq!(plain_text("<a href=\"https://x.y/?a=1&amp;b=2\">link</a>"), "link");
        assert_eq!(plain_text("&lt;tag&gt; &quot;q&quot; &apos;s&apos; &#65;&#x42;"), "<tag> \"q\" 's' AB");
        assert_eq!(plain_text("1 < 2 & 3 > 2 &bogus; &"), "1 < 2 & 3 > 2 &bogus; &");
        assert_eq!(plain_text("line1\n  line2"), "line1\n  line2");
        assert_eq!(plain_text("<img src=\"x\" alt=\"pic\"/>ok"), "ok");
        assert_eq!(plain_text("unterminated <b"), "unterminated <b");
        assert_eq!(plain_text("ünï <b>cödé</b>"), "ünï cödé");
    }

    #[test]
    fn image_rgb_with_stride() {
        // 2x2 RGB, rowstride 8 (2 bytes padding).
        let data = [1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12];
        let img = image_from_raw(2, 2, 8, false, 8, 3, &data).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(img.rgba, [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]);
    }

    #[test]
    fn image_rgba() {
        let data = [10, 20, 30, 40, 50, 60, 70, 0];
        let img = image_from_raw(2, 1, 8, true, 8, 4, &data).unwrap();
        assert_eq!(img.rgba, data);
    }

    #[test]
    fn image_invalid() {
        let data = [0u8; 16];
        assert!(image_from_raw(2, 2, 8, true, 16, 4, &data).is_none());
        assert!(image_from_raw(2, 2, 8, true, 8, 2, &data).is_none());
        assert!(image_from_raw(0, 2, 8, true, 8, 4, &data).is_none());
        assert!(image_from_raw(5000, 1, 20000, true, 8, 4, &data).is_none());
        assert!(image_from_raw(2, 2, 4, true, 8, 4, &data).is_none());
        assert!(image_from_raw(2, 3, 8, true, 8, 4, &data).is_none());
        assert!(image_from_raw(2, 2, -8, true, 8, 4, &data).is_none());
        assert!(image_from_raw(2, 2, 8, true, 8, 4, &data[..15]).is_none());
    }

    #[test]
    fn image_downscale() {
        let (w, h) = (256usize, 64usize);
        let mut data = Vec::with_capacity(w * h * 4);
        for i in 0..w * h {
            // Every other pixel transparent black: must not darken the average.
            data.extend_from_slice(if i % 2 == 0 { &[200, 100, 50, 255] } else { &[0, 0, 0, 0] });
        }
        let img = image_from_raw(w as i32, h as i32, (w * 4) as i32, true, 8, 4, &data).unwrap();
        assert_eq!((img.width, img.height), (128, 32));
        assert_eq!(img.rgba.len(), 128 * 32 * 4);
        assert_eq!(&img.rgba[..4], &[200, 100, 50, 128]);
    }

    fn v<'a>(x: impl Into<Variant<'a>>) -> OwnedVariant {
        OwnedVariant::try_from(x.into()).unwrap()
    }

    fn raw(hints: HashMap<String, OwnedVariant>) -> Raw {
        Raw {
            app_name: "app".into(),
            app_icon: String::new(),
            summary: "s".into(),
            body: "a &amp; b".into(),
            actions: vec!["default".into(), "Open".into(), "dangling".into()],
            hints,
            expire_timeout: -1,
        }
    }

    #[test]
    fn hints() {
        let pixels: Vec<u8> = vec![255, 0, 0, 255];
        let image = zbus::Structure::from((1i32, 1i32, 4i32, true, 8i32, 4i32, pixels));
        let hints = HashMap::from([
            ("urgency".to_owned(), v(2u8)),
            ("desktop-entry".to_owned(), v("org.app")),
            ("transient".to_owned(), v(1i32)),
            ("resident".to_owned(), v(true)),
            ("image-path".to_owned(), v("file:///tmp/a%20b.png")),
            ("image-data".to_owned(), v(image)),
        ]);
        let n = build(7, raw(hints), 42);
        assert_eq!(n.id, 7);
        assert_eq!(n.urgency, Urgency::Critical);
        assert_eq!(n.desktop_entry, "org.app");
        assert!(n.transient && n.resident);
        assert_eq!(n.icon, "/tmp/a b.png");
        assert_eq!(n.body, "a & b");
        assert_eq!(n.actions, [("default".to_owned(), "Open".to_owned())]);
        assert_eq!(n.image, Some(Image { width: 1, height: 1, rgba: vec![255, 0, 0, 255] }));
        assert_eq!((n.timeout_ms, n.time), (-1, 42));
    }

    #[test]
    fn hint_fallbacks() {
        let hints = HashMap::from([
            ("urgency".to_owned(), v(Variant::Variant(Box::new(Variant::U8(0))))),
            ("desktop-entry".to_owned(), v("firefox")),
            ("transient".to_owned(), v(0u8)),
        ]);
        let n = build(1, raw(hints), 0);
        assert_eq!(n.urgency, Urgency::Low);
        assert_eq!(n.icon, "firefox");
        assert!(!n.transient && !n.resident && n.image.is_none());
        let mut r = raw(HashMap::new());
        r.app_icon = "dialog-information".into();
        let n = build(1, r, 0);
        assert_eq!((n.icon.as_str(), n.urgency), ("dialog-information", Urgency::Normal));
    }

    #[test]
    fn ids() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let n = Notifier::new(rt.handle().clone());
        assert_eq!(n.next_id(), 1);
        assert_eq!(n.next_id(), 2);
        n.inner.last.store(u32::MAX - 1, Ordering::Relaxed);
        assert_eq!(n.next_id(), u32::MAX);
        assert_eq!(n.next_id(), 1);
        // Before the server runs, signals are dropped.
        n.closed(1, CloseReason::Dismissed);
        n.action(1, "default");
    }
}
