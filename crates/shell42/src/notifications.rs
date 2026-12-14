//! Notification popups (a stack on one output) and the shared card layout used by the
//! notification center. History lives in the app and is persisted to the cache dir.

use crate::bar::Model;
use crate::popup::PAction;
use crate::popup::ui::{Op, Ui};
use services::notify::{Notif, Urgency};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use ui::{Anchor, Corners, KeyboardMode, Layer, LayerSpec, Pixmap, Rect, SurfaceId};

/// Ids at or above this are the shell's own alerts (never signalled over D-Bus).
pub const INTERNAL_BASE: u32 = 0xF000_0000;
/// App names of the shell's own alerts, one per kind so each can be muted alone.
pub const APP_SHELL: &str = "shell42";
pub const APP_BATTERY: &str = "Battery";
pub const APP_TEMPERATURE: &str = "Temperature";
const PAD: f32 = 12.0;
const ICON: f32 = 40.0;
pub const GAP: f32 = 8.0;

/// A notification currently popped up.
pub struct Popup {
    pub id: u32,
    pub serial: u64,
    pub hovered: bool,
}

pub struct Stack {
    pub surface: SurfaceId,
    pub output: String,
    pub popups: Vec<Popup>,
    pub ops: Vec<Op>,
    pub hits: Vec<crate::popup::ui::Hit>,
    pub h: f32,
    pub pointer: Option<ui::Point>,
}

pub fn spec(cfg: &config::Config, h: f32) -> LayerSpec {
    let n = &cfg.notifications;
    let (v, hz) = match n.position {
        config::Corner::TopRight => (Anchor::TOP, Anchor::RIGHT),
        config::Corner::TopLeft => (Anchor::TOP, Anchor::LEFT),
        config::Corner::BottomRight => (Anchor::BOTTOM, Anchor::RIGHT),
        config::Corner::BottomLeft => (Anchor::BOTTOM, Anchor::LEFT),
    };
    LayerSpec {
        namespace: "shell42-notifications".into(),
        layer: Layer::Overlay,
        anchor: v | hz,
        size: (n.width.max(200), h.round().max(1.0) as u32),
        exclusive_zone: 0,
        margin: (10, 10, 10, 10),
        keyboard: KeyboardMode::None,
        solid: false,
    }
}

/// Converts straight RGBA to a premultiplied pixmap.
pub fn pixmap(img: &services::notify::Image) -> Option<Rc<Pixmap>> {
    let mut pm = Pixmap::new(img.width, img.height)?;
    if img.rgba.len() < (img.width * img.height * 4) as usize {
        return None;
    }
    for (d, s) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(img.rgba.as_chunks::<4>().0) {
        let a = s[3] as u16;
        d[0] = ((s[0] as u16 * a + 127) / 255) as u8;
        d[1] = ((s[1] as u16 * a + 127) / 255) as u8;
        d[2] = ((s[2] as u16 * a + 127) / 255) as u8;
        d[3] = s[3];
    }
    Some(Rc::new(pm))
}

pub fn age(time: i64) -> String {
    let now = chrono::Local::now().timestamp();
    let d = (now - time).max(0);
    match d {
        0..60 => "now".into(),
        60..3600 => format!("{}m", d / 60),
        3600..86400 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}

/// The name a notification is muted by: the app name, else the desktop entry.
pub fn mute_key(n: &Notif) -> Option<&str> {
    [n.app_name.as_str(), n.desktop_entry.as_str()].into_iter().find(|s| !s.is_empty())
}

pub fn is_muted(n: &Notif, muted: &[String]) -> bool {
    mute_key(n).is_some_and(|k| muted.iter().any(|m| m == k))
}

/// Lays out one card at `u.y`; `body_lines` caps the body. Clicking runs the default action.
/// One notification; `mute` adds the mute button (center only).
pub fn card(u: &mut Ui, m: &Model, n: &Notif, body_lines: u8, images: &HashMap<u32, Rc<Pixmap>>, mute: bool) {
    let t = u.t;
    let x0 = u.pad;
    let w = u.inner();
    let y0 = u.y;
    let tx = x0 + PAD + ICON + PAD;
    let tw = (x0 + w - PAD - tx).max(40.0);
    let small = u.small.clone();
    let bold = u.bold.clone();
    let font = u.font.clone();

    let head = u.lay(if n.app_name.is_empty() { "Notification" } else { &n.app_name }, &small);
    let ago = u.lay(&age(n.time), &small);
    let summary = u.text.layout_wrapped(&n.summary, &bold, tw, 2);
    let body = (!n.body.is_empty()).then(|| u.text.layout_wrapped(&n.body, &font, tw, body_lines));
    let buttons: Vec<&(String, String)> = n.actions.iter().filter(|(k, l)| k != "default" && !l.is_empty()).collect();
    let mut h = PAD + head.height + 4.0 + summary.height + body.as_ref().map_or(0.0, |b| b.height + 2.0) + PAD;
    if !buttons.is_empty() {
        h += 34.0;
    }
    h = h.max(PAD * 2.0 + ICON);
    let r = Rect::new(x0, y0, w, h);

    // Whole card first: later hits (close, buttons) win.
    let hov = u.hit(r, PAction::NotifDefault(n.id), None, false);
    let bg = if hov { t.bg_highlight } else { t.bg };
    u.rect(r, Corners::all(t.radius), bg.with_alpha(0.97));
    if n.urgency == Urgency::Critical {
        u.ops.push(Op::Stroke(r, Corners::all(t.radius), 1.5, t.red));
    } else {
        u.ops.push(Op::Stroke(r, Corners::all(t.radius), 1.0, t.muted));
    }

    let ir = Rect::new(x0 + PAD, y0 + PAD, ICON, ICON);
    let icon = images.get(&n.id).cloned().or_else(|| {
        let name = if n.icon.is_empty() { n.desktop_entry.as_str() } else { n.icon.as_str() };
        (!name.is_empty()).then(|| crate::bar::named_icon(m, name.trim_start_matches("file://"), 80)).flatten()
    });
    match icon {
        Some(pm) => u.image(pm, ir),
        None => {
            let f = u.icon.clone().sized(28.0);
            let l = u.lay("\u{f009a}", &f);
            u.text_at(l.clone(), ir.x + (ICON - l.width) / 2.0, ir.y + (ICON - l.height) / 2.0, t.fg_muted);
        }
    }

    let mut y = y0 + PAD;
    let close_x = x0 + w - PAD - 16.0;
    // Mute sits left of the close button; the age moves left of it.
    let mute = mute.then(|| mute_key(n)).flatten().filter(|k| !m.cfg.notifications.muted.iter().any(|x| x == k));
    let right = if mute.is_some() { close_x - 24.0 } else { close_x };
    u.ops.push(Op::Text(head.clone(), tx, y, t.fg_muted, Rect::new(tx, y, (right - ago.width - 8.0 - tx).max(0.0), head.height)));
    u.text_at(ago.clone(), right - 6.0 - ago.width, y, t.fg_muted);
    if let Some(k) = mute {
        u.glyph_button(right, y - 2.0, "\u{f009b}", t.fg_muted, t.yellow, PAction::NotifMute(k.to_owned()));
    }
    u.glyph_button(close_x, y - 2.0, "\u{f0156}", t.fg_muted, t.red, PAction::NotifDismiss(n.id));
    y += head.height + 4.0;
    u.ops.push(Op::Text(summary.clone(), tx, y, t.fg, Rect::new(tx, y, tw, summary.height)));
    y += summary.height;
    if let Some(b) = body {
        y += 2.0;
        u.ops.push(Op::Text(b.clone(), tx, y, t.fg_muted, Rect::new(tx, y, tw, b.height)));
        y += b.height;
    }
    if !buttons.is_empty() {
        y += 6.0;
        let bw = ((tw - 6.0 * (buttons.len() as f32 - 1.0)) / buttons.len() as f32).max(40.0);
        for (i, (key, label)) in buttons.iter().enumerate() {
            let br = Rect::new(tx + i as f32 * (bw + 6.0), y, bw, 28.0);
            let hb = u.hit(br, PAction::NotifAction(n.id, key.clone()), None, false);
            u.rect(br, Corners::all(6.0), if hb { t.accent } else { t.bg_dark });
            let l = u.lay(label, &small);
            u.ops.push(Op::Text(l.clone(), br.x + ((bw - l.width) / 2.0).max(6.0), br.y + (28.0 - l.height) / 2.0, t.fg, br.inset(6.0, 0.0)));
        }
    }
    u.y = y0 + h + GAP;
}

/// Rebuilds the stack's content; returns its height.
pub fn rebuild(s: &mut Stack, m: &Model, history: &[Notif], images: &HashMap<u32, Rc<Pixmap>>, text: &mut ui::TextEngine) -> f32 {
    let w = m.cfg.notifications.width.max(200) as f32;
    let mut u = Ui::new(text, m.cfg, w, s.pointer, None);
    u.pad = 0.0;
    u.y = 0.0;
    for p in &s.popups {
        if let Some(n) = history.iter().rev().find(|n| n.id == p.id) {
            card(&mut u, m, n, 4, images, false);
        }
    }
    let h = (u.y - GAP).max(1.0);
    s.ops = u.ops;
    s.hits = u.hits;
    s.h = h;
    h
}

pub fn hit_at(s: &Stack, p: ui::Point) -> Option<&crate::popup::ui::Hit> {
    s.hits.iter().rev().find(|h| h.rect.contains(p))
}

/// Index of the card under `p` (by order of popups).
pub fn card_at(s: &Stack, p: ui::Point) -> Option<u32> {
    s.hits.iter().rev().find_map(|h| match &h.action {
        PAction::NotifDefault(id) if h.rect.contains(p) => Some(*id),
        _ => None,
    })
}

/// The notification center (bar bell popup).
pub fn center(m: &Model, u: &mut Ui) {
    let t = u.t;
    u.pad = 10.0;
    u.y = 10.0;
    crate::popup::content::switch_header(u, "Do not disturb", m.cfg.notifications.dnd, PAction::Dnd);
    u.sep();
    if m.notif.is_empty() {
        u.label("No notifications", t.muted);
        return;
    }
    u.row(Some(("\u{f0e25}", t.fg)), "Clear all", None, PAction::NotifClearAll, false);
    u.y += 4.0;
    for n in m.notif.iter().rev().take(50) {
        card(u, m, n, 6, m.notif_images, true);
    }
}

fn history_path() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"));
    base.join("shell42/notifications.json")
}

pub fn load_history() -> Vec<Notif> {
    std::fs::read(history_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_history(h: &[Notif]) {
    let p = history_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("json.tmp");
    // Notifications can be private: owner-only file.
    let write = |b: Vec<u8>| {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?.write_all(&b)
    };
    let res = serde_json::to_vec(h).map_err(std::io::Error::other).and_then(write).and_then(|()| std::fs::rename(&tmp, &p));
    if let Err(e) = res {
        log::warn!("notification history: {e}");
    }
}
