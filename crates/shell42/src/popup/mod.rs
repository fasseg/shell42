//! Bar popups: one open at a time across all outputs, each its own Overlay layer surface,
//! sliding out of the bar with the anchor pill blended into it (bridge + concave fillets,
//! painted by the bar). A transparent shield on the Top layer closes it on outside clicks.

pub mod content;
pub mod picker;
pub mod prefs;
pub mod ui;

use crate::bar::Model;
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

pub struct Open {
    pub kind: Kind,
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

/// Geometry the bar needs to blend the anchor pill into the popup.
#[derive(Debug, Clone, Copy)]
pub struct Join {
    pub anchor: Rect,
    /// 0 = detached, 1 = fully joined.
    pub t: f32,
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

    /// Distance the popup is pushed back into the bar (h = hidden, 0 = fully out).
    pub fn slide(&self, anim: Duration) -> f32 {
        let p = self.progress(anim);
        match self.closing {
            None => self.h * (1.0 - out_cubic(p)),
            Some(from) => from + (self.h - from) * in_cubic(p),
        }
    }

    pub fn join(&self, anim: Duration) -> Join {
        let t = if self.h > 0.0 && !is_dialog(&self.kind) { 1.0 - self.slide(anim) / self.h } else { 0.0 };
        Join { anchor: self.anchor, t }
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_h - self.h).max(0.0)
    }

    /// Hit under a surface-local point.
    pub fn hit_at(&self, p: Point) -> Option<&Hit> {
        let p = Point { x: p.x, y: p.y + self.scroll };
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
        Kind::Workspaces | Kind::Idle => 300.0,
        Kind::Network => 340.0,
        Kind::Notifications => cfg.notifications.width.max(200) as f32 + 20.0,
         _ => WIDTH_DEFAULT,
    }
}

/// Builds the popup's content into `o` and returns the content height.
pub fn rebuild(o: &mut Open, m: &Model, text: &mut TextEngine) -> f32 {
    let pointer = o.pointer.map(|p| Point { x: p.x, y: p.y + o.scroll });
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

/// Horizontal placement: centred on the anchor, kept on the output.
pub fn place_x(anchor: Rect, w: f32, out_w: f32) -> f32 {
    let x = anchor.x + anchor.w / 2.0 - w / 2.0;
    x.min(out_w - w - 4.0).max(4.0)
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
    out_size: (f32, f32),
    serial: u64,
) -> Open {
    let w = width(&kind, &State::default(), m.cfg);
    let x = place_x(anchor, w, out_size.0);
    let mut o = Open {
        kind,
        output: output.name.clone(),
        bar,
        surface: bar,
        shield: bar,
        anchor,
        x,
        w,
        h: 0.0,
        content_h: 0.0,
        max_h: (out_size.1 - m.cfg.bar.height as f32 - 40.0).max(120.0),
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
    o.surface = ctx.create_layer(output, &if dialog { dialog_spec(w, o.h) } else { popup_spec(m.cfg, x, w, o.h) });
    o
}

/// Paints the popup surface: background and content, slid towards the bar.
pub fn paint(o: &Open, cfg: &config::Config, text: &mut TextEngine, c: &mut ::ui::Canvas) {
    let t = &cfg.theme;
    let anim = Duration::from_millis(t.anim_ms as u64);
    let dir = match cfg.bar.position {
        config::Position::Bottom => 1.0,
        config::Position::Top => -1.0,
    };
    let slide = if is_dialog(&o.kind) { 0.0 } else { o.slide(anim) * dir };
    c.set_offset(0.0, slide);
    // The settings dialog is a working window: opaque.
    let bg = t.bg.with_alpha(if o.kind == Kind::Prefs { 1.0 } else { t.popup_alpha });
    // The app menu draws its own two panels.
    if o.kind == Kind::AppMenu {
        let lh = o.h;
        c.fill_rrect(Rect::new(0.0, 0.0, 220.0, lh), ::ui::Corners::all(t.radius), bg);
        if o.w > 220.0 {
            c.fill_rrect(Rect::new(226.0, 0.0, o.w - 226.0, lh), ::ui::Corners::all(t.radius), bg);
        }
    } else {
        c.fill_rrect(Rect::new(0.0, 0.0, o.w, o.h), ::ui::Corners::all(t.radius), bg);
    }
    if is_dialog(&o.kind) {
        c.stroke_rrect(Rect::new(0.0, 0.0, o.w, o.h), ::ui::Corners::all(t.radius), 1.0, t.muted);
    }
    c.set_offset(0.0, slide - o.scroll);
    ui::paint_ops(&o.ops, c, text);
    if o.max_scroll() > 0.0 {
        let track = o.h - 2.0 * t.radius;
        let thumb = (track * o.h / o.content_h).max(24.0);
        let y = t.radius + (track - thumb) * o.scroll / o.max_scroll();
        c.set_offset(0.0, slide);
        c.fill_rrect(Rect::new(o.w - 5.0, y, 3.0, thumb), ::ui::Corners::all(1.5), t.muted);
    }
    c.set_offset(0.0, 0.0);
}
