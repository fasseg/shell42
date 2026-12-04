//! The per-output bar: items laid out left/right of the window-button area, each a "pill".

use crate::app::HyprView;
use crate::popup::{Join, Kind};
use config::{Color, Config, Position};
use services::labels::Labels;
use services::network::NetState;
use services::power::{ChargeState, PowerState};
use services::sys::SysStats;
use std::rc::Rc;
use ui::{
    Anchor, Canvas, Corners, Font, KeyboardMode, Layer, LayerSpec, OutputRef, Pixmap, Point, Rect, SurfaceId,
    TextEngine, TextLayout,
};

static LOGO_SVG: &[u8] = include_bytes!("../../../assets/shell42.svg");

/// What a click on a bar region does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Window address (`0x…`).
    FocusWindow(String),
    Popup(Kind),
    Tray { address: String, click: TrayClick },
    ToggleMute(AudioTarget),
    ToggleIdle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioTarget {
    Sink,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClick {
    Activate,
    Secondary,
    Menu,
}

/// Icon cache shared by all bars: key = (icon source signature, physical px).
pub type IconCache = std::cell::RefCell<std::collections::HashMap<(u64, u32), Option<Rc<Pixmap>>>>;

pub struct BarState {
    pub surface: SurfaceId,
    pub output: OutputRef,
    /// Clickable regions from the last paint.
    pub hits: Vec<Hit>,
    pub hovered: Option<usize>,
    logo: Option<(u32, Rc<Pixmap>)>,
}

pub struct Hit {
    pub rect: Rect,
    /// Whole pill (popup anchor).
    pub pill: Rect,
    pub action: Action,
    pub right: Option<Action>,
    pub middle: Option<Action>,
    /// Workspace this region belongs to (window buttons), for right-click/scroll.
    pub workspace: Option<i64>,
    /// Scrolling here changes this device's volume.
    pub audio: Option<AudioTarget>,
    /// Hover tooltip.
    pub tooltip: Option<Tip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tip {
    Volume,
    Clock,
}

impl BarState {
    pub fn new(surface: SurfaceId, output: OutputRef) -> Self {
        Self { surface, output, hits: Vec::new(), hovered: None, logo: None }
    }

    pub fn hit(&self, p: Point) -> Option<usize> {
        self.hits.iter().position(|h| h.rect.contains(p))
    }

    fn logo(&mut self, px: u32) -> Option<Rc<Pixmap>> {
        if self.logo.as_ref().is_none_or(|(s, _)| *s != px) {
            self.logo = ui::icon::svg(LOGO_SVG, px).map(|p| (px, Rc::new(p)));
        }
        self.logo.as_ref().map(|(_, p)| p.clone())
    }
}

/// Read-only view of everything the bar shows.
pub struct Model<'a> {
    pub cfg: &'a Config,
    pub view: &'a HyprView,
    pub sys: &'a SysStats,
    pub labels: &'a Labels,
    pub power: &'a PowerState,
    pub net: &'a NetState,
    pub claude: &'a services::claude::Usage,
    pub smetrics: &'a services::smetrics::Smetrics,
    pub audio: &'a services::audio::AudioState,
    pub logi: &'a services::logi::LogiState,
    pub bt: &'a services::bluetooth::BtState,
    pub profiles: &'a services::profiles::Profiles,
    /// Idle inhibitor active.
    pub idle: bool,
    /// Launcher recents (desktop ids, newest first).
    pub recent: &'a [String],
    pub clip: &'a [services::clipboard::Entry],
    pub pass: &'a [String],
    /// Notification history, oldest first.
    pub notif: &'a [services::notify::Notif],
    pub notif_images: &'a std::collections::HashMap<u32, Rc<Pixmap>>,
    pub tray: &'a [services::tray::Item],
    pub apps: &'a [services::apps::App],
    pub icons: &'a IconCache,
    pub icon_theme: Option<&'a str>,
    /// Open popup's anchor blend, for the bar on `.0`.
    pub join: Option<(SurfaceId, Join)>,
}

pub fn layer_spec(cfg: &Config) -> LayerSpec {
    let edge = match cfg.bar.position {
        Position::Top => Anchor::TOP,
        Position::Bottom => Anchor::BOTTOM,
    };
    LayerSpec {
        namespace: "shell42-bar".into(),
        layer: Layer::Top,
        anchor: edge | Anchor::LEFT | Anchor::RIGHT,
        size: (0, cfg.bar.height),
        exclusive_zone: cfg.bar.height as i32,
        margin: (0, 0, 0, 0),
        keyboard: KeyboardMode::None,
        solid: false,
    }
}

const PAD_X: f32 = 12.0;
const EDGE: f32 = 8.0;
const BUTTON_GAP: f32 = 6.0;
const HOVER: Color = Color::rgba(255, 255, 255, 26);
const GRAPH_USAGE: Color = Color::rgba(0xE8, 0xED, 0xF2, 230);
const GRAPH_FREQ: Color = Color::rgba(0xC2, 0xA5, 0x6D, 200);

enum Seg {
    Text(Rc<TextLayout>, Color),
    Graph { w: f32, series: Vec<(Vec<f32>, Color)> },
    Image(Rc<Pixmap>, f32),
    /// Zero-width overlay at the lower right of the previous segment.
    Badge(Rc<TextLayout>, Color),
}

impl Seg {
    fn width(&self) -> f32 {
        match self {
            Seg::Text(l, _) => l.width,
            Seg::Graph { w, .. } => *w,
            Seg::Image(_, s) => *s,
            Seg::Badge(..) => 0.0,
        }
    }
}

struct Pill {
    segs: Vec<Seg>,
    /// Fixed content width (from a template string) so numbers don't make the bar jitter.
    min_content: f32,
    pad: f32,
    action: Action,
    right: Option<Action>,
    /// Per-segment hits (tray icons): (left, right, middle) for each segment.
    seg_actions: Vec<(Action, Option<Action>, Option<Action>)>,
    /// Scroll targets, parallel to `seg_actions`.
    seg_audio: Vec<Option<AudioTarget>>,
    tooltip: Option<Tip>,
    gap: f32,
}

impl Pill {
    fn new(action: Action) -> Self {
        Self { segs: Vec::new(), min_content: 0.0, pad: PAD_X, action, right: None, seg_actions: Vec::new(), seg_audio: Vec::new(), tooltip: None, gap: 0.0 }
    }

    fn content(&self) -> f32 {
        self.segs.iter().map(Seg::width).sum::<f32>() + self.gap * self.segs.len().saturating_sub(1) as f32
    }

    fn width(&self, ih: f32) -> f32 {
        let content = self.content();
        (content.max(self.min_content) + 2.0 * self.pad).max(ih)
    }
}

struct Painter<'a, 'c> {
    c: &'a mut Canvas<'c>,
    text: &'a mut TextEngine,
    font: Font,
    icon_font: Font,
    ih: f32,
    y: f32,
}

impl Painter<'_, '_> {
    fn layout(&mut self, s: &str) -> Rc<TextLayout> {
        let f = self.font.clone();
        self.text.layout(s, &f)
    }

    fn icon(&mut self, s: &str) -> Rc<TextLayout> {
        let f = self.icon_font.clone();
        self.text.layout(s, &f)
    }

    fn text_seg(&mut self, s: &str, color: Color) -> Seg {
        Seg::Text(self.layout(s), color)
    }

    /// Paints `p` at `x`; returns its rect and each segment's rect.
    fn pill(&mut self, p: &Pill, x: f32, bg: Color, corners: Corners, hovered: bool) -> (Rect, Vec<Rect>) {
        let r = Rect::new(x, self.y, p.width(self.ih), self.ih);
        self.c.fill_rrect(r, corners, bg);
        if hovered {
            self.c.fill_rrect(r, corners, HOVER);
        }
        let mut cx = r.x + (r.w - p.content()) / 2.0;
        let mut seg_rects = Vec::with_capacity(p.segs.len());
        for s in &p.segs {
            seg_rects.push(Rect::new(cx - p.gap / 2.0, r.y, s.width() + p.gap, r.h));
            match s {
                Seg::Text(l, col) => {
                    self.c.text(self.text, l, cx, r.y + (self.ih - l.height) / 2.0, *col);
                }
                Seg::Graph { w, series } => {
                    let g = Rect::new(cx, r.y + 6.0, *w, self.ih - 12.0);
                    for (vals, col) in series {
                        self.c.fill_graph(g, vals, *col);
                    }
                }
                Seg::Image(pm, size) => {
                    self.c.pixmap(pm, Rect::new(cx, r.y + (self.ih - size) / 2.0, *size, *size));
                }
                Seg::Badge(l, col) => {
                    self.c.text(self.text, l, cx - l.width * 0.6, r.bottom() - l.height - 2.0, *col);
                }
            }
            cx += s.width() + p.gap;
        }
        (r, seg_rects)
    }
}

/// Splits the item list around the window-button area.
fn split_items(items: &[String]) -> (Vec<&str>, bool, Vec<&str>) {
    let windows_at = items.iter().position(|i| i == "windows");
    let (left, right): (Vec<&str>, Vec<&str>) = match windows_at {
        Some(i) => (items[..i].iter().map(String::as_str).collect(), items[i + 1..].iter().map(String::as_str).collect()),
        None => {
            // Without window buttons the spacer stays, so default-left items stay left.
            let before = |k: &str| {
                let d = config::DEFAULT_ITEMS;
                let pos = d.iter().position(|x| *x == k);
                let w = d.iter().position(|x| *x == "windows");
                matches!((pos, w), (Some(p), Some(w)) if p < w)
            };
            items.iter().map(String::as_str).partition(|k| before(k))
        }
    };
    let mut right = right;
    right.retain(|k| *k != "settings");
    right.push("settings");
    (left, windows_at.is_some(), right)
}

pub fn paint(bar: &mut BarState, m: &Model, text: &mut TextEngine, c: &mut Canvas) {
    bar.hits.clear();
    let cfg = m.cfg;
    let t = &cfg.theme;
    let (w, h) = c.size();
    let ih = cfg.bar.item_height as f32;
    let y = ((h - ih) / 2.0).round();
    let scale = c.scale();
    let logo = bar.logo(((ih - 8.0) * scale).round() as u32);
    let mut p = Painter {
        c,
        text,
        font: Font::new(&cfg.general.font, cfg.general.font_size),
        icon_font: Font::new(&cfg.general.icon_font, cfg.general.font_size + 2.0),
        ih,
        y,
    };
    let join = m.join.filter(|(s, _)| *s == bar.surface).map(|(_, j)| j);
    let top = cfg.bar.position == Position::Top;
    let monitor = m.view.monitors.iter().find(|mo| mo.name == bar.output.name);
    let active_ws = monitor.map(|mo| mo.active_workspace.id);

    let (left, has_windows, right) = split_items(&cfg.bar.items);
    let spacing = cfg.bar.spacing as f32;

    let build = |p: &mut Painter, key: &str| -> Option<Pill> { item(p, key, m, active_ws, logo.clone()) };
    let left_pills: Vec<Pill> = left.iter().filter_map(|k| build(&mut p, k)).collect();
    let right_pills: Vec<Pill> = right.iter().filter_map(|k| build(&mut p, k)).collect();

    let mut x = EDGE;
    for pill in &left_pills {
        let r = place(bar, &mut p, pill, x, t, join.as_ref(), top);
        x = r.right() + spacing;
    }
    let area_start = x;

    let right_w: f32 = right_pills.iter().map(|q| q.width(ih)).sum::<f32>() + spacing * right_pills.len().saturating_sub(1) as f32;
    let mut rx = w - EDGE - right_w;
    let area_end = rx - spacing;
    for pill in &right_pills {
        let r = place(bar, &mut p, pill, rx, t, join.as_ref(), top);
        rx = r.right() + spacing;
    }

    if has_windows && area_end > area_start {
        window_buttons(bar, m, &mut p, Rect::new(area_start, y, area_end - area_start, ih), active_ws);
    }
}

/// Bridge between the anchor pill and the popup, plus concave fillets where it meets the
/// popup edge; fades in with the slide.
fn blend_anchor(c: &mut Canvas, j: &Join, t: &config::Theme, top: bool) {
    if j.t <= 0.0 {
        return;
    }
    let a = j.anchor;
    let (_, h) = c.size();
    let col = t.bg.with_alpha(t.popup_alpha * j.t);
    if top {
        let gap = h - a.bottom();
        let r = t.radius.min(gap);
        c.fill_rect(Rect::new(a.x, a.bottom() - 1.0, a.w, gap + 1.0), col);
        c.fill_fillet(a.x - r, h - r, r, 0, col);
        c.fill_fillet(a.right(), h - r, r, 1, col);
    } else {
        let gap = a.y;
        let r = t.radius.min(gap);
        c.fill_rect(Rect::new(a.x, 0.0, a.w, gap + 1.0), col);
        c.fill_fillet(a.x - r, 0.0, r, 3, col);
        c.fill_fillet(a.right(), 0.0, r, 2, col);
    }
}

/// Paints a pill and records its hit regions. Hover is tracked per hit, so a pill with
/// per-segment hits only highlights as a whole when it has a single hit.
fn place(bar: &mut BarState, p: &mut Painter, pill: &Pill, x: f32, t: &config::Theme, join: Option<&Join>, top: bool) -> Rect {
    let first = bar.hits.len();
    let hovered = match pill.seg_actions.is_empty() {
        true => bar.hovered == Some(first),
        false => bar.hovered.is_some_and(|h| h >= first && h < first + pill.seg_actions.len()),
    };
    let joined = join.filter(|j| (j.anchor.x - x).abs() < 0.5 && (j.anchor.y - p.y).abs() < 0.5);
    let (bg, corners) = match joined {
        Some(j) => {
            let (r, f) = (t.radius, t.radius * (1.0 - j.t));
            blend_anchor(p.c, j, t, top);
            (t.bg_dark, if top { Corners(r, r, f, f) } else { Corners(f, f, r, r) })
        }
        None => (t.bg, Corners::all(t.radius)),
    };
    let (r, mut segs) = p.pill(pill, x, bg, corners, hovered);
    if pill.seg_actions.is_empty() {
        bar.hits.push(Hit { rect: r, pill: r, action: pill.action.clone(), right: pill.right.clone(), middle: None, workspace: None, audio: None, tooltip: pill.tooltip });
    } else {
        // Outer segments own the pill's padding, so the whole pill is clickable.
        if let Some(f) = segs.first_mut() {
            f.w += f.x - r.x;
            f.x = r.x;
        }
        if let Some(l) = segs.last_mut() {
            l.w = r.right() - l.x;
        }
        for (i, (sr, (l, rt, mid))) in segs.into_iter().zip(&pill.seg_actions).enumerate() {
            let audio = pill.seg_audio.get(i).copied().flatten();
            bar.hits.push(Hit { rect: sr, pill: r, action: l.clone(), right: rt.clone(), middle: mid.clone(), workspace: None, audio, tooltip: pill.tooltip });
        }
    }
    r
}

/// Tray icon for `it` at `px` physical pixels, cached across bars and repaints.
/// Themed icon by name (or absolute path), cached.
pub fn named_icon(m: &Model, name: &str, px: u32) -> Option<Rc<Pixmap>> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ("named", name).hash(&mut h);
    let key = (h.finish(), px);
    if let Some(v) = m.icons.borrow().get(&key) {
        return v.clone();
    }
    let pm = ui::icon::lookup(name, px as u16, m.icon_theme, None).and_then(|p| ui::icon::load(&p, px)).map(Rc::new);
    m.icons.borrow_mut().insert(key, pm.clone());
    pm
}

fn tray_icon(m: &Model, it: &services::tray::Item, px: u32) -> Option<Rc<Pixmap>> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match (&it.icon_name, &it.icon_pixmap) {
        (Some(n), _) => (n, &it.icon_theme_path).hash(&mut h),
        (None, Some(pm)) => pm.argb.hash(&mut h),
        (None, None) => return None,
    }
    let key = (h.finish(), px);
    if let Some(v) = m.icons.borrow().get(&key) {
        return v.clone();
    }
    let from_name = it.icon_name.as_deref().and_then(|n| {
        let dir = it.icon_theme_path.as_deref().map(std::path::Path::new);
        ui::icon::lookup(n, px as u16, m.icon_theme, dir).and_then(|p| ui::icon::load(&p, px))
    });
    let pm = from_name
        .or_else(|| it.icon_pixmap.as_ref().and_then(|p| ui::icon::from_argb_be(p.width, p.height, &p.argb, px)))
        .map(Rc::new);
    m.icons.borrow_mut().insert(key, pm.clone());
    pm
}

/// Builds one bar item, or `None` when it has nothing to show.
fn item(p: &mut Painter, key: &str, m: &Model, active_ws: Option<i64>, logo: Option<Rc<Pixmap>>) -> Option<Pill> {
    let t = &m.cfg.theme;
    let mut pill = Pill::new(Action::Popup(Kind::Settings));
    match key {
        "app_menu" => {
            pill.action = Action::Popup(Kind::AppMenu);
            pill.pad = 4.0;
            pill.segs.push(Seg::Image(logo?, p.ih - 8.0));
        }
        "tray" => {
            let size = 18.0;
            let px = (size * p.c.scale()).round() as u32;
            pill.gap = 8.0;
            pill.pad = 10.0;
            for it in m.tray.iter().filter(|i| !i.passive) {
                let Some(icon) = tray_icon(m, it, px) else { continue };
                pill.segs.push(Seg::Image(icon, size));
                let tray = |click| Action::Tray { address: it.address.clone(), click };
                let left = if it.item_is_menu { tray(TrayClick::Menu) } else { tray(TrayClick::Activate) };
                pill.seg_actions.push((left, Some(tray(TrayClick::Menu)), Some(tray(TrayClick::Secondary))));
            }
            if pill.segs.is_empty() {
                return None;
            }
        }
        "workspace" => {
            pill.action = Action::Popup(Kind::AppList);
            let f = p.font.clone().bold();
            pill.segs.push(Seg::Text(p.text.layout(&active_ws?.to_string(), &f), t.blue));
        }
        "cpu" => {
            pill.action = Action::Popup(Kind::Cpu);
            pill.pad = 6.0;
            let pad = |q: &std::collections::VecDeque<f32>| {
                let n = m.cfg.cpu.history.max(2);
                let mut v = vec![0.0; n.saturating_sub(q.len())];
                v.extend(q.iter().copied());
                v
            };
            pill.segs.push(Seg::Graph {
                w: m.cfg.cpu.graph_width as f32,
                series: vec![(pad(&m.sys.freq_history), GRAPH_FREQ), (pad(&m.sys.cpu_history), GRAPH_USAGE)],
            });
        }
        "temperature" => {
            let c = m.sys.temp?;
            pill.action = Action::Popup(Kind::Temperature);
            pill.min_content = p.layout("\u{f050f} 888°C").width;
            let col = if c >= m.cfg.temperature.warn { t.yellow } else { t.fg };
            pill.segs.push(p.text_seg(&format!("\u{f050f} {c:.0}°C"), col));
        }
        "network" => {
            if !m.net.available {
                return None;
            }
            pill.action = Action::Popup(Kind::Network);
            let l = p.icon(m.net.glyph());
            pill.segs.push(Seg::Text(l, t.fg));
            if m.net.vpn_active() {
                let f = Font::new(&m.cfg.general.icon_font, 10.0);
                pill.segs.push(Seg::Badge(p.text.layout("\u{f0582}", &f), t.green));
            }
        }
        "notifications" => {
            pill.action = Action::Popup(Kind::Notifications);
            let dnd = m.cfg.notifications.dnd;
            let g = match (dnd, m.notif.is_empty()) {
                (true, _) => "\u{f009b}",
                (false, true) => "\u{f009a}",
                (false, false) => "\u{f116b}",
            };
            let l = p.icon(g);
            pill.segs.push(Seg::Text(l, if dnd { t.fg_muted } else { t.fg }));
            if !m.notif.is_empty() {
                pill.gap = 6.0;
                pill.segs.push(p.text_seg(&m.notif.len().min(99).to_string(), t.fg_muted));
            }
        }
        "bluetooth" => {
            if !m.bt.available {
                return None;
            }
            pill.action = Action::Popup(Kind::Bluetooth);
            let col = if !m.bt.powered { t.fg_muted } else if m.bt.devices.iter().any(|d| d.connected) { t.blue } else { t.fg };
            let l = p.icon(m.bt.glyph());
            pill.segs.push(Seg::Text(l, col));
        }
        "idle" => {
            pill.action = Action::ToggleIdle;
            pill.right = Some(Action::Popup(Kind::Idle));
            let (g, col) = if m.idle { ("\u{f0176}", t.cyan) } else { ("\u{f06ca}", t.fg_muted) };
            let l = p.icon(g);
            pill.segs.push(Seg::Text(l, col));
            if m.profiles.available {
                pill.gap = 8.0;
                let l = p.icon(services::profiles::Profiles::glyph(&m.profiles.active));
                pill.segs.push(Seg::Text(l, t.fg));
                pill.seg_actions.push((Action::ToggleIdle, Some(Action::Popup(Kind::Idle)), None));
                pill.seg_actions.push((Action::Popup(Kind::Idle), None, None));
            }
        }
        "volume" => {
            pill.tooltip = Some(Tip::Volume);
            let a = m.audio;
            if !a.available {
                return None;
            }
            pill.gap = 12.0;
            let mut seg = |pill: &mut Pill, node: Option<&services::audio::Node>, on: &str, off: &str, target| {
                let (txt, col) = match node {
                    Some(n) if n.mute => (format!("{off} {:.0}%", n.volume * 100.0), t.fg_muted),
                    Some(n) => (format!("{on} {:.0}%", n.volume * 100.0), t.fg),
                    None => (off.to_owned(), t.fg_muted),
                };
                pill.segs.push(p.text_seg(&txt, col));
                pill.seg_actions.push((Action::Popup(Kind::Volume), None, Some(Action::ToggleMute(target))));
                pill.seg_audio.push(Some(target));
            };
            seg(&mut pill, a.sink(), "\u{f057e} ", "\u{f075f} ", AudioTarget::Sink);
            seg(&mut pill, a.source(), "\u{f036c}", "\u{f036d}", AudioTarget::Source);
            pill.min_content = p.layout("\u{f057e}  888%").width + p.layout("\u{f036c} 888%").width + pill.gap;
        }
        "battery" => {
            let b = m.power.laptop.as_ref()?;
            pill.action = Action::Popup(Kind::Battery);
            pill.min_content = p.layout("\u{f0084} 100%").width;
            let charging = matches!(b.state, ChargeState::Charging | ChargeState::Full | ChargeState::PendingCharge) && !m.power.on_battery;
            let col = if b.percentage <= m.cfg.battery.crit {
                t.red
            } else if b.percentage <= m.cfg.battery.warn {
                t.yellow
            } else {
                t.fg
            };
            let glyph = services::power::battery_glyph(b.percentage, charging);
            pill.segs.push(p.text_seg(&format!("{glyph} {:.0}%", b.percentage), col));
        }
        "claude" => {
            let u = m.claude;
            let no_token = u.token == services::claude::Token::None;
            let session = u.session();
            if session.is_none() && !no_token {
                return None;
            }
            pill.action = Action::Popup(Kind::Claude);
            pill.min_content = p.layout("\u{f09d1}  888%").width;
            let (txt, col) = match session {
                _ if no_token => ("n/a".to_owned(), t.fg_muted),
                Some(r) => {
                    let col = match services::claude::rank(r.pct, r.severity.as_deref(), m.cfg.claude.warn, m.cfg.claude.crit) {
                        2 => t.red,
                        1 => t.yellow,
                        _ => t.fg,
                    };
                    (format!("{:.0}%", r.pct), col)
                }
                None => return None,
            };
            pill.segs.push(p.text_seg(&format!("\u{f09d1}  {txt}"), col));
        }
        "smetrics" => {
            use services::smetrics::Health;
            let sm = m.smetrics;
            pill.action = Action::Popup(Kind::Smetrics);
            let sev_col = |s: &str| match s {
                "critical" => t.red,
                "warning" => t.yellow,
                "info" => t.blue,
                _ => t.fg,
            };
            match sm.health() {
                Health::Hidden => return None,
                Health::Ok => {
                    let l = p.icon("\u{f048b}");
                    pill.segs.push(Seg::Text(l, t.fg));
                    let f = Font::new(&m.cfg.general.icon_font, 10.0);
                    pill.segs.push(Seg::Badge(p.text.layout("\u{f012c}", &f), t.green));
                }
                Health::Warn => {
                    let col = sev_col(sm.health_severity());
                    let n = sm.alert_count();
                    let label = if n > 0 { format!("\u{f0026} {n}") } else { "\u{f0026}".into() };
                    pill.segs.push(p.text_seg(&label, col));
                }
                Health::Down => pill.segs.push(p.text_seg("!", t.red)),
            }
        }
        "clock" => {
            pill.tooltip = Some(Tip::Clock);
            pill.action = Action::Popup(Kind::Calendar);
            let now = chrono::Local::now().format(&m.cfg.clock.format).to_string();
            pill.segs.push(p.text_seg(&now, t.fg));
        }
        "workspace_menu" => {
            pill.action = Action::Popup(Kind::Workspaces);
            let n = m.view.workspaces.iter().filter(|w| w.id > 0).count();
            pill.segs.push(p.text_seg(&format!("\u{f10ac}  {n}"), t.fg));
        }
        "displays" => {
            pill.action = Action::Popup(Kind::Displays);
            let l = p.icon("\u{f0379}");
            pill.segs.push(Seg::Text(l, t.fg));
        }
        "power" => {
            pill.action = Action::Popup(Kind::Power);
            let l = p.icon("\u{23fb}");
            pill.segs.push(Seg::Text(l, t.fg));
        }
        "settings" => {
            pill.action = Action::Popup(Kind::Settings);
            let l = p.icon("\u{f0493}");
            pill.segs.push(Seg::Text(l, t.fg));
        }
        // Service-backed items (tray, volume, network, battery, …) appear once their service lands.
        _ => return None,
    }
    Some(pill)
}

/// Button widths for `n` buttons in `avail` px: `max` each when they fit, shrunk evenly down to
/// `min`, then left at `min` (the caller clips).
pub fn button_width(n: usize, avail: f32, max: f32, min: f32) -> f32 {
    if n == 0 {
        return 0.0;
    }
    let fit = (avail - BUTTON_GAP * (n - 1) as f32) / n as f32;
    fit.clamp(min, max)
}

fn window_buttons(bar: &mut BarState, m: &Model, p: &mut Painter, area: Rect, active_ws: Option<i64>) {
    let t = &m.cfg.theme;
    // One button per window on this monitor's regular workspaces, by workspace then position.
    let on_here = |ws: i64| m.view.workspaces.iter().any(|w| w.id == ws && w.monitor == bar.output.name);
    let mut wins: Vec<_> = m.view.clients.iter().filter(|c| c.mapped && c.workspace.id > 0 && on_here(c.workspace.id)).collect();
    wins.sort_by_key(|c| (c.workspace.id, c.at[0], c.at[1]));
    // Highlight: the most recently focused window of the monitor's visible workspace.
    let current = wins.iter().filter(|c| Some(c.workspace.id) == active_ws).min_by_key(|c| c.focus_history_id).map(|c| c.address.clone());
    let bw = button_width(wins.len(), area.w, m.cfg.bar.window_button.max_width as f32, m.cfg.bar.window_button.min_width as f32);
    let mut x = area.x;
    for win in wins {
        let label = m.labels.display_for(&win.class, &win.title);
        let active = current.as_deref() == Some(win.address.as_str());
        let r = Rect::new(x, area.y, bw, area.h);
        if r.x >= area.right() {
            break;
        }
        let vis = Rect::new(r.x, r.y, r.w.min(area.right() - r.x), r.h);
        let i = bar.hits.len();
        let joined = m.join.filter(|(s, j)| *s == bar.surface && (j.anchor.x - vis.x).abs() < 0.5).map(|(_, j)| j);
        let corners = match joined {
            Some(j) => {
                let top = m.cfg.bar.position == Position::Top;
                blend_anchor(p.c, &j, t, top);
                let (r, f) = (t.radius, t.radius * (1.0 - j.t));
                if top { Corners(r, r, f, f) } else { Corners(f, f, r, r) }
            }
            None => Corners::all(t.radius),
        };
        p.c.fill_rrect(vis, corners, if joined.is_some() { t.bg_dark } else { t.bg });
        if active {
            p.c.stroke_rrect(vis, corners, 2.0, t.accent);
        }
        if bar.hovered == Some(i) {
            p.c.fill_rrect(vis, corners, HOVER);
        }
        let l = p.layout(&label);
        let inner = vis.inset(PAD_X.min(vis.w / 4.0), 0.0);
        let tx = if l.width <= inner.w { inner.x + (inner.w - l.width) / 2.0 } else { inner.x };
        let col = if Some(win.workspace.id) == active_ws { t.fg } else { t.fg_muted };
        p.c.text_clipped(p.text, &l, tx, r.y + (r.h - l.height) / 2.0, col, inner);
        bar.hits.push(Hit {
            rect: vis,
            pill: vis,
            action: Action::FocusWindow(win.address.clone()),
            right: Some(Action::Popup(Kind::WindowMenu(win.address.clone()))),
            middle: None,
            workspace: Some(win.workspace.id),
            audio: None,
            tooltip: None,
        });
        x += bw + BUTTON_GAP;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        assert_eq!(button_width(0, 100.0, 204.0, 48.0), 0.0);
        assert_eq!(button_width(2, 1000.0, 204.0, 48.0), 204.0);
        assert_eq!(button_width(4, 418.0, 204.0, 48.0), 100.0);
        assert_eq!(button_width(10, 100.0, 204.0, 48.0), 48.0);
    }

    #[test]
    fn split() {
        let items: Vec<String> = ["app_menu", "windows", "clock"].iter().map(|s| (*s).into()).collect();
        let (l, w, r) = split_items(&items);
        assert_eq!((l, w, r), (vec!["app_menu"], true, vec!["clock", "settings"]));
        let items: Vec<String> = ["clock", "app_menu", "settings"].iter().map(|s| (*s).into()).collect();
        let (l, w, r) = split_items(&items);
        assert_eq!((l, w, r), (vec!["app_menu"], false, vec!["clock", "settings"]));
    }
}
