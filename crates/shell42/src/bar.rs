//! The per-output bar: items laid out left/right of the window-button area, each a "pill".

use crate::app::HyprView;
use crate::popup::{Join, Kind, TabSrc};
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
    /// Bar item key, so a popup opened here can wear the item as its tab.
    pub item: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tip {
    Volume,
    Clock,
    Label(&'static str),
    /// Window address.
    Window(String),
    /// Tray item address.
    Tray(String),
    Workspace(i64),
    Cpu,
    Temperature,
    Network,
    Notifications,
    Bluetooth,
    Idle,
    Profile,
    Tlp,
    Battery,
    Claude,
    Smetrics,
}

impl BarState {
    pub fn new(surface: SurfaceId, output: OutputRef) -> Self {
        Self { surface, output, hits: Vec::new(), hovered: None, logo: None }
    }

    pub fn hit(&self, p: Point) -> Option<usize> {
        self.hits.iter().position(|h| h.rect.contains(p))
    }

    pub fn logo(&mut self, px: u32) -> Option<Rc<Pixmap>> {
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
    pub tlp: &'a services::tlp::Tlp,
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
        size: (0, cfg.bar.height()),
        exclusive_zone: cfg.bar.height() as i32,
        margin: (0, 0, 0, 0),
        keyboard: KeyboardMode::None,
        solid: false,
    }
}

const PAD_X: f32 = 12.0;
const BUTTON_GAP: f32 = 6.0;
const HOVER: Color = Color::rgba(255, 255, 255, 26);
/// Lightens the active window button.
const ACTIVE: Color = Color::rgba(255, 255, 255, 46);

/// Popup background: the theme bg lightened like an active window button, so popups stand
/// apart from the bar items; `alpha` is the popup opacity.
pub fn popup_bg(t: &config::Theme, alpha: f32) -> Color {
    let a = ACTIVE.a as f32 / 255.0;
    let mix = |b: u8, o: u8| (b as f32 * (1.0 - a) + o as f32 * a).round() as u8;
    Color::rgba(mix(t.bg.r, ACTIVE.r), mix(t.bg.g, ACTIVE.g), mix(t.bg.b, ACTIVE.b), 255).with_alpha(alpha)
}

/// CPU graph colours: (frequency bars, usage area).
pub fn cpu_graph_colors(t: &config::Theme) -> (Color, Color) {
    (t.blue.with_alpha(0.45), t.cyan.with_alpha(0.7))
}

enum Seg {
    Text(Rc<TextLayout>, Color),
    /// `bars` drawn first, `areas` on top.
    Graph { w: f32, bars: Option<(Vec<f32>, Color)>, areas: Vec<(Vec<f32>, Color)> },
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
    /// Per-segment tooltips, parallel to `seg_actions`; `None` falls back to `tooltip`.
    seg_tips: Vec<Option<Tip>>,
    gap: f32,
    /// Item key (`bar.items`).
    key: String,
}

impl Pill {
    fn new(action: Action) -> Self {
        Self { segs: Vec::new(), min_content: 0.0, pad: PAD_X, action, right: None, seg_actions: Vec::new(), seg_audio: Vec::new(), tooltip: None, seg_tips: Vec::new(), gap: 0.0, key: String::new() }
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
    /// Items stand on the stripe (square feet with fillets) instead of floating.
    tabs: bool,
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
                Seg::Graph { w, bars, areas } => {
                    let g = Rect::new(cx, r.y + 6.0, *w, self.ih - 12.0);
                    if let Some((vals, col)) = bars {
                        self.c.fill_bars(g, vals, *col);
                    }
                    for (vals, col) in areas {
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
    let top = cfg.bar.position == Position::Top;
    let (stripe, pad) = (cfg.bar.stripe as f32, cfg.bar.padding as f32);
    let edge_gap = if stripe > 0.0 { stripe } else { pad };
    let y = if top { edge_gap } else { h - edge_gap - ih };
    let scale = c.scale();
    let logo = bar.logo(((ih - 8.0) * scale).round() as u32);
    let mut p = Painter {
        c,
        text,
        font: Font::new(&cfg.general.font, cfg.general.font_size),
        icon_font: Font::new(&cfg.general.icon_font, cfg.general.font_size + 2.0),
        ih,
        y,
        tabs: stripe > 0.0,
    };
    let join = m.join.filter(|(s, _)| *s == bar.surface).map(|(_, j)| j);
    let lifted = join.and_then(|j| Some((j.anchor?, j.rise)));
    let monitor = m.view.monitors.iter().find(|mo| mo.name == bar.output.name);
    let active_ws = monitor.map(|mo| mo.active_workspace.id);

    let (left, has_windows, right) = split_items(&cfg.bar.items);
    let spacing = cfg.bar.spacing as f32;
    // The open popup's background, passing behind the items and the stripe.
    if let Some(j) = join {
        let r = t.radius;
        let k = if top { Corners(0.0, 0.0, r, r) } else { Corners(r, r, 0.0, 0.0) };
        p.c.fill_rrect(j.fill, k, popup_bg(t, t.popup_alpha));
    }
    // Stripe along the screen edge; the items stand on it like tabs.
    if stripe > 0.0 {
        p.c.fill_rect(Rect::new(0.0, if top { 0.0 } else { h - stripe }, w, stripe), t.bg);
    }

    let build = |p: &mut Painter, key: &str| -> Option<Pill> {
        item(p, key, m, active_ws, logo.clone()).map(|mut q| {
            q.key = key.to_owned();
            q
        })
    };
    let left_pills: Vec<Pill> = left.iter().filter_map(|k| build(&mut p, k)).collect();
    let right_pills: Vec<Pill> = right.iter().filter_map(|k| build(&mut p, k)).collect();

    let mut x = pad;
    for pill in &left_pills {
        let r = place(bar, &mut p, pill, x, t, lifted, top, spacing);
        x = r.right() + spacing;
    }
    let area_start = x;

    let right_w: f32 = right_pills.iter().map(|q| q.width(ih)).sum::<f32>() + spacing * right_pills.len().saturating_sub(1) as f32;
    let mut rx = w - pad - right_w;
    let area_end = rx - spacing;
    for pill in &right_pills {
        let r = place(bar, &mut p, pill, rx, t, lifted, top, spacing);
        rx = r.right() + spacing;
    }

    if has_windows && area_end > area_start {
        window_buttons(bar, m, &mut p, Rect::new(area_start, y, area_end - area_start, ih), active_ws);
    }
}

/// Corners of an item: with `tabs`, square on the stripe side and `away` on the other; else
/// `away` towards the popup and the full radius on the edge side.
fn tab_corners(away: f32, full: f32, top: bool, tabs: bool) -> Corners {
    let e = if tabs { 0.0 } else { full };
    if top { Corners(e, e, away, away) } else { Corners(away, away, e, e) }
}

/// Concave fillets on both sides of an item where it meets the stripe, so it flows into it.
fn tab_feet(c: &mut Canvas, r: Rect, rad: f32, top: bool, col: Color) {
    if top {
        c.fill_fillet(r.x - rad, r.y, rad, 3, col);
        c.fill_fillet(r.right(), r.y, rad, 2, col);
    } else {
        c.fill_fillet(r.x - rad, r.bottom() - rad, rad, 0, col);
        c.fill_fillet(r.right(), r.bottom() - rad, rad, 1, col);
    }
}

/// Vertical shift of an item lifted `rise` out of its slot (away from the screen edge).
fn lift(rise: f32, top: bool) -> f32 {
    if top { rise } else { -rise }
}

/// Paints a pill and records its hit regions. Hover is tracked per hit, so a pill with
/// per-segment hits only highlights as a whole when it has a single hit.
#[allow(clippy::too_many_arguments)]
/// `lifted`: the open popup's tab slot and how far it has risen.
fn place(bar: &mut BarState, p: &mut Painter, pill: &Pill, x: f32, t: &config::Theme, lifted: Option<(Rect, f32)>, top: bool, spacing: f32) -> Rect {
    let first = bar.hits.len();
    let hovered = match pill.seg_actions.is_empty() {
        true => bar.hovered == Some(first),
        false => bar.hovered.is_some_and(|h| h >= first && h < first + pill.seg_actions.len()),
    };
    let joined = lifted.filter(|(a, _)| (a.x - x).abs() < 0.5 && (a.y - p.y).abs() < 0.5).map(|(_, rise)| rise);
    let home = Rect::new(x, p.y, pill.width(p.ih), p.ih);
    let (r, mut segs) = match joined {
        // Lifted out towards the popup, which carries on drawing it past the bar's edge.
        Some(rise) => {
            let dy = lift(rise, top);
            p.y += dy;
            let (r, segs) = p.pill(pill, x, popup_bg(t, t.popup_alpha), tab_corners(t.radius, t.radius, top, true), false);
            p.y -= dy;
            let back = |r: Rect| Rect::new(r.x, r.y - dy, r.w, r.h);
            (back(r), segs.into_iter().map(back).collect())
        }
        None => {
            if p.tabs {
                tab_feet(p.c, home, t.radius.min(spacing / 2.0), top, t.bg);
            }
            p.pill(pill, x, t.bg, tab_corners(t.radius, t.radius, top, p.tabs), hovered)
        }
    };
    let item = Some(pill.key.clone()).filter(|k| !k.is_empty());
    if pill.seg_actions.is_empty() {
        bar.hits.push(Hit { rect: r, pill: r, action: pill.action.clone(), right: pill.right.clone(), middle: None, workspace: None, audio: None, tooltip: pill.tooltip.clone(), item });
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
            let tooltip = pill.seg_tips.get(i).cloned().flatten().or_else(|| pill.tooltip.clone());
            bar.hits.push(Hit { rect: sr, pill: r, action: l.clone(), right: rt.clone(), middle: mid.clone(), workspace: None, audio, tooltip, item: item.clone() });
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
            pill.tooltip = Some(Tip::Label("Applications"));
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
                pill.seg_tips.push(Some(Tip::Tray(it.address.clone())));
            }
            if pill.segs.is_empty() {
                return None;
            }
        }
        "workspace" => {
            pill.action = Action::Popup(Kind::AppList);
            pill.tooltip = Some(Tip::Workspace(active_ws?));
            let f = p.font.clone().bold();
            pill.segs.push(Seg::Text(p.text.layout(&active_ws?.to_string(), &f), t.blue));
        }
        "cpu" => {
            pill.action = Action::Popup(Kind::Cpu);
            pill.tooltip = Some(Tip::Cpu);
            pill.pad = 6.0;
            let pad = |q: &std::collections::VecDeque<f32>| {
                let n = m.cfg.cpu.history.max(2);
                let mut v = vec![0.0; n.saturating_sub(q.len())];
                v.extend(q.iter().copied());
                v
            };
            let (freq, usage) = cpu_graph_colors(t);
            pill.segs.push(Seg::Graph {
                w: m.cfg.cpu.graph_width as f32,
                bars: Some((pad(&m.sys.freq_history), freq)),
                areas: vec![(pad(&m.sys.cpu_history), usage)],
            });
        }
        "temperature" => {
            let c = m.sys.temp?;
            pill.action = Action::Popup(Kind::Temperature);
            pill.tooltip = Some(Tip::Temperature);
            pill.min_content = p.layout("\u{f050f} 888°C").width;
            let col = if c >= m.cfg.temperature.warn { t.yellow } else { t.fg };
            pill.segs.push(p.text_seg(&format!("\u{f050f} {c:.0}°C"), col));
        }
        "network" => {
            if !m.net.available {
                return None;
            }
            pill.action = Action::Popup(Kind::Network);
            pill.tooltip = Some(Tip::Network);
            let l = p.icon(m.net.glyph());
            pill.segs.push(Seg::Text(l, t.fg));
            if m.net.vpn_active() {
                let f = Font::new(&m.cfg.general.icon_font, 10.0);
                pill.segs.push(Seg::Badge(p.text.layout("\u{f0582}", &f), t.green));
            }
        }
        "notifications" => {
            pill.action = Action::Popup(Kind::Notifications);
            pill.tooltip = Some(Tip::Notifications);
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
            pill.tooltip = Some(Tip::Bluetooth);
            let col = if !m.bt.powered { t.fg_muted } else if m.bt.devices.iter().any(|d| d.connected) { t.blue } else { t.fg };
            let l = p.icon(m.bt.glyph());
            pill.segs.push(Seg::Text(l, col));
        }
        "idle" => {
            pill.action = Action::ToggleIdle;
            pill.right = Some(Action::Popup(Kind::Idle));
            pill.tooltip = Some(Tip::Idle);
            let (g, col) = if m.idle { ("\u{f0176}", t.cyan) } else { ("\u{f06ca}", t.fg_muted) };
            let l = p.icon(g);
            pill.segs.push(Seg::Text(l, col));
            if m.profiles.available {
                pill.gap = 8.0;
                let l = p.icon(services::profiles::Profiles::glyph(&m.profiles.active));
                pill.segs.push(Seg::Text(l, t.fg));
                pill.seg_actions.push((Action::ToggleIdle, Some(Action::Popup(Kind::Idle)), None));
                pill.seg_actions.push((Action::Popup(Kind::Idle), None, None));
                pill.seg_tips = vec![Some(Tip::Idle), Some(Tip::Profile)];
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
            pill.tooltip = Some(Tip::Battery);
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
        "tlp" => {
            if !m.tlp.available {
                return None;
            }
            pill.action = Action::Popup(Kind::Tlp);
            pill.tooltip = Some(Tip::Tlp);
            let g = services::profiles::Profiles::glyph(m.tlp.profile.map_or("", |p| p.arg()));
            let l = p.icon(g);
            pill.segs.push(Seg::Text(l, if m.tlp.manual.is_some() { t.cyan } else { t.fg }));
        }
        "claude" => {
            let u = m.claude;
            let no_token = u.token == services::claude::Token::None;
            let session = u.session();
            if session.is_none() && !no_token {
                return None;
            }
            pill.action = Action::Popup(Kind::Claude);
            pill.tooltip = Some(Tip::Claude);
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
            pill.tooltip = Some(Tip::Smetrics);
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
            pill.tooltip = Some(Tip::Label("Workspaces"));
            let n = m.view.workspaces.iter().filter(|w| w.id > 0).count();
            pill.segs.push(p.text_seg(&format!("\u{f10ac}  {n}"), t.fg));
        }
        "displays" => {
            pill.action = Action::Popup(Kind::Displays);
            pill.tooltip = Some(Tip::Label("Displays"));
            let l = p.icon("\u{f0379}");
            pill.segs.push(Seg::Text(l, t.fg));
        }
        "power" => {
            pill.action = Action::Popup(Kind::Power);
            pill.tooltip = Some(Tip::Label("Power"));
            let l = p.icon("\u{23fb}");
            pill.segs.push(Seg::Text(l, t.fg));
        }
        "settings" => {
            pill.action = Action::Popup(Kind::Settings);
            pill.tooltip = Some(Tip::Label("Settings"));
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
    let top = m.cfg.bar.position == Position::Top;
    for win in wins {
        let active = current.as_deref() == Some(win.address.as_str());
        let r = Rect::new(x, area.y, bw, area.h);
        if r.x >= area.right() {
            break;
        }
        let vis = Rect::new(r.x, r.y, r.w.min(area.right() - r.x), r.h);
        let i = bar.hits.len();
        let joined = m.join.filter(|(s, j)| *s == bar.surface && j.anchor.is_some_and(|a| (a.x - vis.x).abs() < 0.5)).map(|(_, j)| j);
        match joined {
            Some(j) => {
                let lifted = Rect::new(vis.x, vis.y + lift(j.rise, top), vis.w, vis.h);
                p.c.fill_rrect(lifted, tab_corners(t.radius, t.radius, top, true), popup_bg(t, t.popup_alpha));
                window_label(p, m, win, lifted, active_ws);
            }
            None => {
                let corners = tab_corners(t.radius, t.radius, top, p.tabs);
                if p.tabs {
                    tab_feet(p.c, vis, t.radius.min(BUTTON_GAP / 2.0), top, t.bg);
                }
                p.c.fill_rrect(vis, corners, t.bg);
                if active {
                    p.c.fill_rrect(vis, corners, ACTIVE);
                }
                if bar.hovered == Some(i) {
                    p.c.fill_rrect(vis, corners, HOVER);
                }
                window_label(p, m, win, vis, active_ws);
            }
        }
        bar.hits.push(Hit {
            rect: vis,
            pill: vis,
            action: Action::FocusWindow(win.address.clone()),
            right: Some(Action::Popup(Kind::WindowMenu(win.address.clone()))),
            middle: None,
            workspace: Some(win.workspace.id),
            audio: None,
            tooltip: Some(Tip::Window(win.address.clone())),
            item: None,
        });
        x += bw + BUTTON_GAP;
    }
}

/// A window button's label, centred (or left-aligned and clipped) in `r`.
fn window_label(p: &mut Painter, m: &Model, win: &hypr::Client, r: Rect, active_ws: Option<i64>) {
    let t = &m.cfg.theme;
    let l = p.layout(&m.labels.display_for(&win.class, &win.title));
    let inner = r.inset(PAD_X.min(r.w / 4.0), 0.0);
    let tx = if l.width <= inner.w { inner.x + (inner.w - l.width) / 2.0 } else { inner.x };
    let col = if Some(win.workspace.id) == active_ws { t.fg } else { t.fg_muted };
    p.c.text_clipped(p.text, &l, tx, r.y + (r.h - l.height) / 2.0, col, inner);
}

/// Paints a popup's folder-tab content (the bar item or window button it was opened from) into
/// `r`; the tab's shape is painted by the popup. `output` picks the active workspace.
pub fn paint_tab(src: &TabSrc, m: &Model, output: &str, logo: Option<Rc<Pixmap>>, text: &mut TextEngine, c: &mut Canvas, r: Rect) {
    let cfg = m.cfg;
    let active_ws = m.view.monitors.iter().find(|mo| mo.name == output).map(|mo| mo.active_workspace.id);
    let mut p = Painter {
        c,
        text,
        font: Font::new(&cfg.general.font, cfg.general.font_size),
        icon_font: Font::new(&cfg.general.icon_font, cfg.general.font_size + 2.0),
        ih: r.h,
        y: r.y,
        tabs: true,
    };
    match src {
        TabSrc::Item(key) => {
            if let Some(pill) = item(&mut p, key, m, active_ws, logo) {
                // Content may have changed width since the slot was laid out: centre it.
                let x = r.x + (r.w - pill.width(r.h)) / 2.0;
                p.pill(&pill, x, Color::rgba(0, 0, 0, 0), Corners::default(), false);
            }
        }
        TabSrc::Window(addr) => {
            if let Some(win) = m.view.clients.iter().find(|w| &w.address == addr) {
                window_label(&mut p, m, win, r, active_ws);
            }
        }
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
    fn popup_bg_is_bg_under_active_tint() {
        let t = config::Theme { bg: Color::rgba(0, 0, 0, 255), ..Default::default() };
        // 46/255 white over black.
        assert_eq!(popup_bg(&t, 1.0), Color::rgba(46, 46, 46, 255));
        assert_eq!(popup_bg(&t, 0.5).a, 128);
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
