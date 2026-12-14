//! Hover tooltips for bar pills (shown after a delay, never while a popup is open).

use crate::bar::{Model, Tip};
use std::rc::Rc;
use ui::{Anchor, Canvas, Corners, Font, KeyboardMode, Layer, LayerSpec, Rect, SurfaceId, TextEngine, TextLayout};

pub const DELAY_MS: u64 = 500;
const PAD: (f32, f32) = (16.0, 10.0);

pub struct Tooltip {
    pub bar: SurfaceId,
    pub anchor: Rect,
    pub tip: Tip,
    pub serial: u64,
    pub surface: Option<SurfaceId>,
}

pub fn text(tip: &Tip, m: &Model) -> String {
    match tip {
        Tip::Volume => {
            let name = |n: Option<&services::audio::Node>| n.map_or("None".to_owned(), |n| n.description.clone());
            format!("Out: {}\n In: {}", name(m.audio.sink()), name(m.audio.source()))
        }
        Tip::Clock => chrono::Local::now().format(&m.cfg.clock.tooltip_format).to_string(),
        Tip::Label(s) => (*s).to_owned(),
        Tip::Window(addr) => match m.view.clients.iter().find(|c| &c.address == addr) {
            Some(c) if c.title.is_empty() => c.class.clone(),
            Some(c) => c.title.clone(),
            None => String::new(),
        },
        Tip::Tray(addr) => m.tray.iter().find(|i| &i.address == addr).map(|i| i.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| i.id.clone())).unwrap_or_default(),
        Tip::Workspace(id) => {
            let n = m.view.workspaces.iter().find(|w| w.id == *id).map_or(0, |w| w.windows);
            format!("Workspace {id}\n{}", count(n as usize, "window"))
        }
        Tip::Cpu => format!("CPU {:.0}%\n{:.2} GHz", m.sys.cpu * 100.0, m.sys.freq_mhz as f32 / 1000.0),
        Tip::Temperature => "CPU temperature".to_owned(),
        Tip::Network => {
            let up: Vec<String> = m
                .net
                .active
                .iter()
                .filter(|c| c.state == 2 && c.kind != "loopback")
                .map(|c| if c.is_vpn() { format!("VPN: {}", c.id) } else { c.id.clone() })
                .collect();
            if up.is_empty() { "Disconnected".to_owned() } else { up.join("\n") }
        }
        Tip::Notifications => {
            let n = match m.notif.len() {
                0 => "No notifications".to_owned(),
                n => count(n, "notification"),
            };
            if m.cfg.notifications.dnd { format!("{n}\nDo not disturb") } else { n }
        }
        Tip::Bluetooth => {
            if !m.bt.powered {
                return "Bluetooth off".to_owned();
            }
            let devs: Vec<String> = m
                .bt
                .devices
                .iter()
                .filter(|d| d.connected)
                .map(|d| match d.battery {
                    Some(b) => format!("{} ({b}%)", d.name),
                    None => d.name.clone(),
                })
                .collect();
            if devs.is_empty() { "Bluetooth on".to_owned() } else { devs.join("\n") }
        }
        Tip::Idle => if m.idle { "Keeping the screen awake" } else { "Screen may idle" }.to_owned(),
        Tip::Profile => format!("Power profile: {}", m.profiles.active),
        Tip::Tlp => {
            let s = m.tlp;
            let profile = s.profile.map_or("unknown", |p| p.label());
            let mode = if s.manual.is_some() { "Pinned" } else { "Automatic" };
            let src = match s.on_ac {
                Some(true) => " · on AC",
                Some(false) => " · on battery",
                None => "",
            };
            format!("TLP: {profile}\n{mode}{src}")
        }
        Tip::Battery => {
            let Some(b) = m.power.laptop.as_ref() else { return String::new() };
            use services::power::ChargeState as S;
            let pct = format!("Battery {:.0}%", b.percentage);
            match b.state {
                S::Charging if b.time_to_full > 0 => format!("{pct}\nCharging, full in {}", hm(b.time_to_full)),
                S::Charging | S::PendingCharge => format!("{pct}\nCharging"),
                S::Discharging if b.time_to_empty > 0 => format!("{pct}\n{} left", hm(b.time_to_empty)),
                S::Full => format!("{pct}\nFully charged"),
                _ => pct,
            }
        }
        Tip::Claude => {
            if m.claude.token == services::claude::Token::None {
                return "Claude: not signed in".to_owned();
            }
            let Some(r) = m.claude.session() else { return String::new() };
            let reset = r
                .resets_at
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string());
            match reset {
                Some(at) => format!("Claude {}: {:.0}%\nResets at {at}", r.label, r.pct),
                None => format!("Claude {}: {:.0}%", r.label, r.pct),
            }
        }
        Tip::Smetrics => {
            let sm = m.smetrics;
            if !sm.connected {
                return "smetrics unreachable".to_owned();
            }
            match (sm.alert_count(), sm.unreachable()) {
                (0, 0) => "All servers healthy".to_owned(),
                (a, 0) => count(a, "alert"),
                (0, u) => format!("{} unreachable", count(u, "server")),
                (a, u) => format!("{}\n{} unreachable", count(a, "alert"), count(u, "server")),
            }
        }
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Seconds as `1h 05m`.
fn hm(secs: i64) -> String {
    let m = secs / 60;
    format!("{}h {:02}m", m / 60, m % 60)
}

fn font(m: &config::Config, tip: &Tip) -> Font {
    match tip {
        Tip::Clock => Font::new(&m.general.font, m.general.font_size + 2.0),
        _ => Font::new(&m.general.font, m.general.font_size - 4.0),
    }
}

fn layouts(s: &str, f: &Font, text: &mut TextEngine) -> Vec<Rc<TextLayout>> {
    s.lines().map(|l| text.layout(l, f)).collect()
}

/// Logical size for the tooltip's current text.
pub fn size(tip: &Tip, m: &Model, text: &mut TextEngine) -> (f32, f32) {
    let ls = layouts(&self::text(tip, m), &font(m.cfg, tip), text);
    let w = ls.iter().map(|l| l.width).fold(0.0, f32::max);
    let h: f32 = ls.iter().map(|l| l.height).sum();
    let pad = if *tip == Tip::Clock { (32.0, 24.0) } else { PAD };
    ((w + 2.0 * pad.0).ceil(), (h + 2.0 * pad.1).ceil())
}

pub fn spec(cfg: &config::Config, x: f32, w: f32, h: f32) -> LayerSpec {
    let (edge, margin) = match cfg.bar.position {
        config::Position::Top => (Anchor::TOP, (5, 0, 0, x.round() as i32)),
        config::Position::Bottom => (Anchor::BOTTOM, (0, 0, 5, x.round() as i32)),
    };
    LayerSpec {
        namespace: "shell42-tooltip".into(),
        layer: Layer::Overlay,
        anchor: edge | Anchor::LEFT,
        size: (w as u32, h as u32),
        exclusive_zone: 0,
        margin,
        keyboard: KeyboardMode::None,
        solid: false,
    }
}

pub fn paint(tip: &Tip, m: &Model, text: &mut TextEngine, c: &mut Canvas) {
    let t = &m.cfg.theme;
    let (w, h) = c.size();
    let r = Rect::new(0.0, 0.0, w, h);
    match tip {
        Tip::Clock => c.fill_rrect(r, Corners::all(t.radius), t.bg_highlight),
        _ => {
            c.fill_rrect(r, Corners::all(4.0), t.bg);
            c.stroke_rrect(r, Corners::all(4.0), 1.0, t.muted);
        }
    }
    let ls = layouts(&self::text(tip, m), &font(m.cfg, tip), text);
    let total: f32 = ls.iter().map(|l| l.height).sum();
    let mut y = (h - total) / 2.0;
    for l in ls {
        let x = if *tip == Tip::Clock { (w - l.width) / 2.0 } else { PAD.0 };
        c.text(text, &l, x, y, t.fg);
        y += l.height;
    }
}
