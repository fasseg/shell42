//! Bar popups: one open at a time across all outputs, each its own Overlay layer surface,
//! sliding out of the bar with the anchor pill blended into it (bridge + concave fillets,
//! painted by the bar). A transparent shield on the Top layer closes it on outside clicks.

pub mod content;
pub mod picker;
pub mod prefs;
pub mod ui;

use crate::bar::Model;
use std::rc::Rc;
use std::time::{Duration, Instant};
use ui::{Hit, Op};
use ::ui::{Anchor, Ctx, KeyboardMode, Layer, LayerSpec, OutputRef, Point, Rect, SurfaceId, TextEngine};

/// Which popup.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    AppMenu,
    AppList,
    /// Window address.
    WindowMenu(String),
    Workspaces,
    Cpu,
    Temperature,
    Claude,
    Volume,
    Network,
    Battery,
    Smetrics,
    Calendar,
    Displays,
    Power,
    Settings,
    Tray(String),
    /// Rename a window class label.
    LabelEdit { class: String },
    Confirm(Confirm),
    Bluetooth,
    /// Keep-awake toggle and power profiles.
    Idle,
    /// TLP profile, switching mode and charge control.
    Tlp,
    /// NetworkManager password prompt.
    Secret(services::nm_agent::SecretRequest),
    Launcher,
    Clipboard,
    Pass,
    Notifications,
    /// Settings dialog.
    Prefs,
}

impl Kind {
    /// Names for `shell42 msg popup <name>`.
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "app_menu" => Self::AppMenu,
            "app_list" => Self::AppList,
            "workspaces" => Self::Workspaces,
            "cpu" => Self::Cpu,
            "temperature" => Self::Temperature,
            "claude" => Self::Claude,
            "volume" => Self::Volume,
            "network" => Self::Network,
            "battery" => Self::Battery,
            "smetrics" => Self::Smetrics,
            "calendar" => Self::Calendar,
            "displays" => Self::Displays,
            "power" => Self::Power,
            "settings" => Self::Settings,
            "prefs" => Self::Prefs,
            "bluetooth" => Self::Bluetooth,
            "idle" => Self::Idle,
            "tlp" => Self::Tlp,
            "launcher" => Self::Launcher,
            "clipboard" => Self::Clipboard,
            "passmenu" => Self::Pass,
            "notifications" => Self::Notifications,
            "logout" => Self::Confirm(Confirm::Logout),
            "reboot" => Self::Confirm(Confirm::Reboot),
            "poweroff" => Self::Confirm(Confirm::Poweroff),
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    Logout,
    Reboot,
    Poweroff,
}

/// What a click inside a popup does. Handled by the app.
#[derive(Debug, Clone, PartialEq)]
pub enum PAction {
    None,
    Close,
    /// Replace this popup with another anchored at the same pill.
    Open(Kind),
    /// Lua dispatcher expression (`hl.dsp.…`).
    Dispatch(String),
    /// Command line run through Hyprland's `exec_cmd` (detached from us).
    Exec(String),
    /// Slider: set cubic volume of node `id` from the click fraction.
    Volume { id: u32 },
    Mute { id: u32 },
    DefaultNode { id: u32 },
    TrayItem { address: String, menu_path: String, id: i32 },
    /// Toggle a bar item's visibility.
    ToggleItem(String),
    /// Calendar month navigation.
    Month(i32),
    /// CPU frequency governor (whitelisted in the handler).
    Governor(String),
    SetScale { output: String, scale: f32 },
    ToggleOutput { output: String, enable: bool },
    MoveWindow { address: String, workspace: i64 },
    CloseWindow(String),
    LabelSave,
    ClaudeRefresh,
    Confirmed(Confirm),
    /// Lua statements run via `eval` (several dispatches at once).
    Eval(String),
    /// App menu category.
    Category(String),
    /// Launch a desktop entry by id.
    Launch(String),
    /// Rearrange windows on this output.
    Rearrange(String),
    /// Temperature sensor for the bar readout.
    Sensor(String),
    /// Toggle an expandable section (smetrics server, tray submenu).
    Expand(String),
    /// Ask the smetrics daemon to reconnect a server.
    Reconnect(String),
    NetToggle { uuid: String, up: bool },
    /// Keep only this output enabled.
    Solo(String),
    Lock,
    ReloadConfig,
    Wifi(bool),
    Scan,
    /// Join a network without a saved profile.
    Join { ssid: String, ap: String },
    Bt(services::bluetooth::BtCmd),
    /// Toggle the idle inhibitor.
    Idle,
    Profile(String),
    Tlp(services::tlp::TlpCmd),
    SecretSubmit,
    /// Show/hide the typed secret.
    Reveal,
    LaunchAction { id: String, idx: usize },
    /// Type the entry's first line into the focused window.
    PassType(String),
    PassCopy(String),
    /// Raw cliphist line.
    ClipCopy(String),
    ClipDelete(String),
    NotifDefault(u32),
    NotifAction(u32, String),
    NotifDismiss(u32),
    NotifClearAll,
    /// Mute an app's notifications (its name as in `notifications.muted`).
    NotifMute(String),
    Dnd,
    PrefTab(usize),
    /// Write a config value (dotted path).
    PrefSet(&'static str, config::edit::Val),
    /// Start editing a text/number field.
    PrefEdit(&'static str),
}

/// Per-popup mutable state that survives rebuilds.
#[derive(Debug, Default)]
pub struct State {
    pub input: String,
    /// Calendar month offset from the current month.
    pub month: i32,
    /// Output the popup belongs to.
    pub output: String,
    pub category: Option<String>,
    pub expanded: std::collections::HashSet<String>,
    /// Typed password (secret dialog); wiped on drop.
    pub secret: services::nm_agent::Secret,
    /// Settings: tab, field being edited (buffer in `input`), last write error.
    pub tab: usize,
    pub editing: Option<&'static str>,
    pub error: Option<String>,
    /// Settings: themes listed by the picker, read when its tab opens.
    pub themes: Vec<config::Theme>,
}

/// Dialogs are centred cards over a dimmed output instead of sliding out of the bar.
pub fn is_dialog(kind: &Kind) -> bool {
    matches!(kind, Kind::LabelEdit { .. } | Kind::Confirm(_) | Kind::Secret(_) | Kind::Prefs) || is_picker(kind)
}

/// Search dialogs: typing filters, Enter picks the selection (or the first result).
pub fn is_picker(kind: &Kind) -> bool {
    matches!(kind, Kind::Launcher | Kind::Clipboard | Kind::Pass)
}

pub fn on_path(cmd: &str) -> bool {
    let first = cmd.split_whitespace().next().unwrap_or_default();
    if first.is_empty() {
        return false;
    }
    if first.contains('/') {
        return std::path::Path::new(first).is_file();
    }
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(first).is_file()))
}

/// The bar element a popup wears as its folder tab.
#[derive(Debug, Clone, PartialEq)]
pub enum TabSrc {
    /// Bar item key (`bar.items`).
    Item(String),
    /// Window button, by address.
    Window(String),
}

/// Folder layout in popup-surface coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Folder {
    pub tab: Rect,
    /// Content area.
    pub body: Rect,
    /// Slide distance at which the tab sits exactly in its bar slot.
    pub travel: f32,
}

/// `anchor` is the tab's slot (bar-local), `x` the popup's left edge, `w`×`h` the body,
/// `bar_h` the bar height. The tab sits on the body's edge facing away from the bar.
pub fn folder(anchor: Rect, x: f32, w: f32, h: f32, bar_h: f32, top: bool) -> Folder {
    let tab_x = anchor.x - x;
    if top {
        Folder { body: Rect::new(0.0, 0.0, w, h), tab: Rect::new(tab_x, h, anchor.w, anchor.h), travel: h + bar_h - anchor.y }
    } else {
        Folder { body: Rect::new(0.0, anchor.h, w, h), tab: Rect::new(tab_x, 0.0, anchor.w, anchor.h), travel: h + anchor.bottom() }
    }
}

pub struct Open {
    pub kind: Kind,
    /// Folder tab (bar popups opened from a visible bar element).
    pub tab: Option<TabSrc>,
    pub top: bool,
    pub bar_h: f32,
    pub output: String,
    pub bar: SurfaceId,
    pub surface: SurfaceId,
    pub shield: SurfaceId,
    /// Anchor pill, bar-local.
    pub anchor: Rect,
    /// Popup left edge, bar-local (= output-local).
    pub x: f32,
    pub w: f32,
    pub h: f32,
    pub content_h: f32,
    /// Height cap (output minus bar and margin).
    pub max_h: f32,
    /// Bar (= output) logical width.
    pub out_w: f32,
    pub started: Instant,
    /// Close animation started from this slide offset.
    pub closing: Option<f32>,
    pub serial: u64,
    pub pointer: Option<Point>,
    pub sel: Option<usize>,
    pub scroll: f32,
    pub ops: Vec<Op>,
    pub hits: Vec<Hit>,
    pub st: State,
}

/// What the bar paints for the open popup: its background passing behind the items, and the
/// anchor lifted out of its slot in step with it.
#[derive(Debug, Clone, Copy)]
pub struct Join {
    /// The tab's slot, if the popup wears one.
    pub anchor: Option<Rect>,
    /// How far the tab has left its slot.
    pub rise: f32,
    /// The popup's background inside the bar, bar-local.
    pub fill: Rect,
}

fn out_cubic(p: f32) -> f32 {
    1.0 - (1.0 - p).powi(3)
}

fn in_cubic(p: f32) -> f32 {
    p * p * p
}

impl Open {
    fn progress(&self, anim: Duration) -> f32 {
        if anim.is_zero() {
            return 1.0;
        }
        (self.started.elapsed().as_secs_f32() / anim.as_secs_f32()).clamp(0.0, 1.0)
    }

    /// The folder layout, if this popup wears a tab.
    pub fn folder(&self) -> Option<Folder> {
        (self.tab.is_some() && !is_dialog(&self.kind)).then(|| folder(self.anchor, self.x, self.w, self.h, self.bar_h, self.top))
    }

    /// Body offset inside the surface (the tab sits above it on a bottom bar).
    pub fn body_off(&self) -> f32 {
        self.folder().map_or(0.0, |f| f.body.y)
    }

    /// Surface height: body plus tab.
    pub fn surf_h(&self) -> f32 {
        self.h + self.folder().map_or(0.0, |f| f.tab.h)
    }

    /// The body's background run on over the bar to the output edge, in surface coordinates.
    /// The surface stops at the bar; the bar paints the rest behind its items (`Join::fill`).
    fn fill(&self) -> Rect {
        let (off, ext) = (self.body_off(), if is_dialog(&self.kind) { 0.0 } else { self.bar_h });
        let y = if self.top { off - ext } else { off };
        Rect::new(0.0, y, self.w, self.h + ext)
    }

    /// Distance the popup is pushed back behind the bar (travel = hidden, 0 = fully out).
    pub fn slide(&self, anim: Duration) -> f32 {
        let p = self.progress(anim);
        let travel = self.folder().map_or(self.h + self.bar_h, |f| f.travel);
        match self.closing {
            None => travel * (1.0 - out_cubic(p)),
            Some(from) => from + (travel - from) * in_cubic(p),
        }
    }

    pub fn join(&self, anim: Duration) -> Option<Join> {
        if is_dialog(&self.kind) {
            return None;
        }
        let s = self.slide(anim);
        let f = self.folder();
        // Surface to bar-local: a bottom bar starts at the surface's bottom edge, a top bar ends
        // at its top edge; the slide pushes towards the output edge.
        let dy = if self.top { self.bar_h - s } else { s - self.surf_h() };
        let fill = self.fill();
        Some(Join {
            anchor: f.map(|_| self.anchor),
            rise: f.map_or(0.0, |f| (f.travel - s).max(0.0)),
            fill: Rect::new(self.x, fill.y + dy, fill.w, fill.h),
        })
    }

    /// Whether a surface-local point is on the tab (at rest).
    pub fn on_tab(&self, p: Point) -> bool {
        self.folder().is_some_and(|f| f.tab.contains(p))
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_h - self.h).max(0.0)
    }

    /// Hit under a surface-local point.
    pub fn hit_at(&self, p: Point) -> Option<&Hit> {
        let p = Point { x: p.x, y: p.y + self.scroll - self.body_off() };
        self.hits.iter().rev().find(|h| h.rect.contains(p))
    }

    pub fn focusables(&self) -> Vec<usize> {
        self.hits.iter().enumerate().filter(|(_, h)| h.focusable).map(|(i, _)| i).collect()
    }
}

pub const WIDTH_DEFAULT: f32 = 300.0;

pub fn width(kind: &Kind, st: &State, cfg: &config::Config) -> f32 {
    match kind {
        Kind::Prefs => prefs::W,
        Kind::Launcher => cfg.launcher.width.clamp(300, 2000) as f32,
        Kind::Clipboard | Kind::Pass => 600.0,
        Kind::AppMenu if st.category.is_some() => 540.0,
        Kind::AppMenu => 220.0,
        Kind::Confirm(_) => 300.0,
        Kind::LabelEdit { .. } | Kind::Secret(_) => 420.0,
        Kind::Bluetooth => 340.0,
        Kind::AppList | Kind::Displays => 340.0,
        Kind::Volume | Kind::Battery => 320.0,
        Kind::Claude | Kind::Temperature => 280.0,
        Kind::Cpu | Kind::Calendar => 260.0,
        Kind::Smetrics => 420.0,
        Kind::WindowMenu(_) | Kind::Settings => 240.0,
        Kind::Power => 200.0,
        Kind::Workspaces | Kind::Idle | Kind::Tlp => 300.0,
        Kind::Network => 340.0,
        Kind::Notifications => cfg.notifications.width.max(200) as f32 + 20.0,
         _ => WIDTH_DEFAULT,
    }
}

/// Builds the popup's content into `o` and returns the content height.
pub fn rebuild(o: &mut Open, m: &Model, text: &mut TextEngine) -> f32 {
    let off = o.body_off();
    let pointer = o.pointer.map(|p| Point { x: p.x, y: p.y + o.scroll - off });
    let mut u = ui::Ui::new(text, m.cfg, o.w, pointer, o.sel);
    content::build(&o.kind, m, &mut o.st, &mut u);
    let h = u.height();
    o.ops = u.ops;
    o.hits = u.hits;
    o.content_h = h;
    h
}

pub fn dialog_spec(w: f32, h: f32) -> LayerSpec {
    LayerSpec {
        namespace: "shell42-dialog".into(),
        layer: Layer::Overlay,
        anchor: Anchor::empty(),
        size: (w.round() as u32, h.round().max(1.0) as u32),
        exclusive_zone: -1,
        margin: (0, 0, 0, 0),
        keyboard: KeyboardMode::Exclusive,
        solid: false,
    }
}

pub fn popup_spec(cfg: &config::Config, x: f32, w: f32, h: f32) -> LayerSpec {
    let edge = match cfg.bar.position {
        config::Position::Top => Anchor::TOP,
        config::Position::Bottom => Anchor::BOTTOM,
    };
    LayerSpec {
        namespace: "shell42-popup".into(),
        layer: Layer::Overlay,
        anchor: edge | Anchor::LEFT,
        size: (w.round() as u32, h.round().max(1.0) as u32),
        exclusive_zone: 0,
        margin: (0, 0, 0, x.round() as i32),
        keyboard: KeyboardMode::Exclusive,
        solid: false,
    }
}

pub fn shield_spec(dialog: bool) -> LayerSpec {
    LayerSpec {
        namespace: "shell42-shield".into(),
        layer: if dialog { Layer::Overlay } else { Layer::Top },
        anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        size: (0, 0),
        exclusive_zone: if dialog { -1 } else { 0 },
        margin: (0, 0, 0, 0),
        keyboard: KeyboardMode::None,
        solid: true,
    }
}

/// Horizontal placement: centred on the anchor, kept on the output. With a tab, the tab also
/// stays `margin` inside the body where the output allows (it must sit exactly over its slot).
pub fn place_x(anchor: Rect, w: f32, out_w: f32, tab_margin: Option<f32>) -> f32 {
    let x = anchor.x + anchor.w / 2.0 - w / 2.0;
    match tab_margin {
        None => x.min(out_w - w - 4.0).max(4.0),
        Some(m) => x.min(anchor.x - m).max(anchor.right() + m - w).min(out_w - w).max(0.0),
    }
}

/// Creates the popup + shield surfaces.
#[allow(clippy::too_many_arguments)]
pub fn create<A: ::ui::App>(
    ctx: &mut Ctx<A>,
    m: &Model,
    output: &OutputRef,
    bar: SurfaceId,
    kind: Kind,
    anchor: Rect,
    tab: Option<TabSrc>,
    out_size: (f32, f32),
    serial: u64,
) -> Open {
    let tab = tab.filter(|_| !is_dialog(&kind));
    let w = width(&kind, &State::default(), m.cfg);
    let x = place_x(anchor, w, out_size.0, tab.as_ref().map(|_| m.cfg.theme.radius));
    let tab_h = if tab.is_some() { anchor.h } else { 0.0 };
    let mut o = Open {
        kind,
        tab,
        top: m.cfg.bar.position == config::Position::Top,
        bar_h: m.cfg.bar.height() as f32,
        output: output.name.clone(),
        bar,
        surface: bar,
        shield: bar,
        anchor,
        x,
        w,
        h: 0.0,
        content_h: 0.0,
        max_h: (out_size.1 - m.cfg.bar.height() as f32 - tab_h - 40.0).max(120.0),
        out_w: out_size.0,
        started: Instant::now(),
        closing: None,
        serial,
        pointer: None,
        sel: None,
        scroll: 0.0,
        ops: Vec::new(),
        hits: Vec::new(),
        st: State { output: output.name.clone(), ..Default::default() },
    };
    if let Kind::LabelEdit { class } = &o.kind {
        o.st.input = m.labels.get(class).map(str::to_owned).unwrap_or_default();
    }
    let ch = rebuild(&mut o, m, &mut ctx.text);
    o.h = ch.min(o.max_h).round();
    let dialog = is_dialog(&o.kind);
    o.shield = ctx.create_layer(output, &shield_spec(dialog));
    o.surface = ctx.create_layer(output, &if dialog { dialog_spec(w, o.h) } else { popup_spec(m.cfg, x, w, o.surf_h()) });
    o
}

/// Paints the popup surface: the folder (body plus tab) and content, slid towards the bar.
/// `logo` is the bar's app-menu logo, for an app-menu tab.
pub fn paint(o: &Open, m: &Model, logo: Option<Rc<::ui::Pixmap>>, text: &mut TextEngine, c: &mut ::ui::Canvas) {
    let t = &m.cfg.theme;
    let anim = Duration::from_millis(t.anim_ms as u64);
    let dir = if o.top { -1.0 } else { 1.0 };
    let dialog = is_dialog(&o.kind);
    let slide = if dialog { 0.0 } else { o.slide(anim) * dir };
    let folder = o.folder();
    let off = o.body_off();
    let k = ::ui::Corners::all(t.radius);
    // Bar popups run square into the output edge.
    let r = t.radius;
    let fk = if dialog { k } else if o.top { ::ui::Corners(0.0, 0.0, r, r) } else { ::ui::Corners(r, r, 0.0, 0.0) };
    c.set_offset(0.0, slide);
    // The settings dialog is a working window: opaque.
    let bg = crate::bar::popup_bg(t, if o.kind == Kind::Prefs { 1.0 } else { t.popup_alpha });
    // The app menu draws its own two panels; the tab sits on the left one.
    let app_menu = o.kind == Kind::AppMenu;
    let fill = o.fill();
    let main = Rect { w: if app_menu { o.w.min(220.0) } else { o.w }, ..fill };
    match folder {
        Some(f) => c.fill_tabbed(main, f.tab, r, r, !o.top, 0.0, bg),
        None => c.fill_rrect(main, fk, bg),
    }
    if app_menu && o.w > 220.0 {
        c.fill_rrect(Rect { x: 226.0, w: o.w - 226.0, ..fill }, fk, bg);
    }
    if dialog {
        c.stroke_rrect(main, k, 1.0, t.muted);
    }
    if let (Some(f), Some(src)) = (folder, &o.tab) {
        crate::bar::paint_tab(src, m, &o.output, logo, text, c, f.tab);
    }
    // Scrolled content must not run over the tab.
    c.set_clip((folder.is_some() && o.max_scroll() > 0.0).then(|| Rect::new(0.0, off, o.w, o.h)));
    c.set_offset(0.0, slide + off - o.scroll);
    ui::paint_ops(&o.ops, c, text);
    c.set_offset(0.0, slide);
    c.set_clip(None);
    if o.max_scroll() > 0.0 {
        let track = o.h - 2.0 * t.radius;
        let thumb = (track * o.h / o.content_h).max(24.0);
        let y = off + t.radius + (track - thumb) * o.scroll / o.max_scroll();
        c.fill_rrect(Rect::new(o.w - 5.0, y, 3.0, thumb), k, t.muted);
    }
    c.set_offset(0.0, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bottom bar 52 high, items 36 high at y = 8 (stripe 8, padding 8).
    const SLOT: Rect = Rect { x: 500.0, y: 8.0, w: 60.0, h: 36.0 };

    #[test]
    fn bottom_bar_tab_rides_on_top() {
        let x = place_x(SLOT, 300.0, 1920.0, Some(10.0));
        let f = folder(SLOT, x, 300.0, 200.0, 52.0, false);
        assert_eq!(f.tab, Rect::new(SLOT.x - x, 0.0, 60.0, 36.0));
        assert_eq!(f.body, Rect::new(0.0, 36.0, 300.0, 200.0));
        // Pushed down by `travel`, the tab's top lands on the slot: the surface (36 + 200 high)
        // ends at the bar's top edge, and the slot starts 8 below it.
        assert_eq!(f.tab.y + f.travel, 36.0 + 200.0 + SLOT.y);
    }

    #[test]
    fn top_bar_tab_hangs_below() {
        let f = folder(SLOT, 400.0, 300.0, 200.0, 52.0, true);
        assert_eq!(f.body, Rect::new(0.0, 0.0, 300.0, 200.0));
        assert_eq!(f.tab, Rect::new(100.0, 200.0, 60.0, 36.0));
        // Pushed up by `travel`, the tab lands on the slot (bar above the surface's top edge).
        assert_eq!(f.tab.y - f.travel, SLOT.y - 52.0);
    }

    #[test]
    fn tab_stays_over_its_slot_near_edges() {
        // Centred, with room for the corner radius on both sides.
        let x = place_x(SLOT, 300.0, 1920.0, Some(10.0));
        assert_eq!(x, 500.0 + 30.0 - 150.0);
        // Left edge: the popup may touch the output edge but never shifts the tab off its slot.
        let left = Rect::new(8.0, 8.0, 36.0, 36.0);
        let x = place_x(left, 220.0, 1920.0, Some(10.0));
        assert_eq!(x, 0.0);
        assert_eq!(folder(left, x, 220.0, 100.0, 52.0, false).tab.x, 8.0);
        // Right edge.
        let right = Rect::new(1920.0 - 8.0 - 36.0, 8.0, 36.0, 36.0);
        let x = place_x(right, 200.0, 1920.0, Some(10.0));
        assert_eq!(x, 1920.0 - 200.0);
        assert_eq!(x + folder(right, x, 200.0, 100.0, 52.0, false).tab.x, right.x);
        // Without a tab, the old 4 px output margin.
        assert_eq!(place_x(left, 220.0, 1920.0, None), 4.0);
    }
}
