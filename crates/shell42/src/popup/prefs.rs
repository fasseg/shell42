//! Settings dialog: tabs of fields described by a schema, read from the live config and written
//! back to `config.toml` through `toml_edit` (comments and unknown keys survive).

use super::ui::{HOVER, Op, Ui};
use super::{PAction, State};
use crate::bar::Model;
use config::edit::Val;
use ui::{Corners, Font, Rect};

pub const W: f32 = 780.0;
const SIDE: f32 = 190.0;
const ROW: f32 = 34.0;
const CTRL_W: f32 = 340.0;
const CTRL_H: f32 = 28.0;
/// Fixed height so switching tabs doesn't resize the dialog.
const H: f32 = 720.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum F {
    Section,
    Bool,
    Int { min: i64, max: i64, step: i64 },
    Float { min: f64, max: f64, step: f64 },
    Text,
    Color,
    Choice(&'static [&'static str]),
    /// Subset of the options, kept in option order.
    Flags(&'static [&'static str]),
    /// Comma-separated strings.
    List,
    /// String list shown one entry per row, each with a remove button labelled with the str.
    Removable(&'static str),
}

pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: F,
}

pub struct Tab {
    pub name: &'static str,
    pub icon: &'static str,
    pub fields: &'static [Field],
}

const fn f(key: &'static str, label: &'static str, kind: F) -> Field {
    Field { key, label, kind }
}
const fn sec(label: &'static str) -> Field {
    Field { key: "", label, kind: F::Section }
}
const fn int(min: i64, max: i64, step: i64) -> F {
    F::Int { min, max, step }
}
const fn flt(min: f64, max: f64, step: f64) -> F {
    F::Float { min, max, step }
}

/// Tab index of the theme picker (no schema fields).
pub const THEMES_TAB: usize = 1;
/// Tab index of the bar item editor (no schema fields).
pub const ITEMS_TAB: usize = 4;

pub const TABS: &[Tab] = &[
    Tab {
        name: "General",
        icon: "\u{f0493}",
        fields: &[
            f("general.font", "Font", F::Text),
            f("general.icon_font", "Icon font", F::Text),
            f("general.font_size", "Font size", flt(8.0, 32.0, 1.0)),
            f("general.icon_theme", "Icon theme", F::Text),
            f("general.terminal", "Terminal", F::Text),
            f("general.file_manager", "File manager", F::Text),
        ],
    },
    Tab { name: "Themes", icon: "\u{f03d8}", fields: &[] },
    Tab {
        name: "Colours",
        icon: "\u{f03d8}",
        fields: &[
            f("theme.bg", "Background", F::Color),
            f("theme.bg_dark", "Background dark", F::Color),
            f("theme.bg_highlight", "Highlight", F::Color),
            f("theme.fg", "Text", F::Color),
            f("theme.fg_muted", "Text muted", F::Color),
            f("theme.muted", "Muted", F::Color),
            f("theme.accent", "Accent", F::Color),
            f("theme.cyan", "Cyan", F::Color),
            f("theme.blue", "Blue", F::Color),
            f("theme.green", "Green", F::Color),
            f("theme.yellow", "Yellow", F::Color),
            f("theme.red", "Red", F::Color),
            f("theme.radius", "Corner radius", flt(0.0, 24.0, 1.0)),
            f("theme.anim_ms", "Animation (ms)", int(0, 1000, 50)),
            f("theme.popup_alpha", "Popup opacity", flt(0.3, 1.0, 0.05)),
        ],
    },
    Tab {
        name: "Bar",
        icon: "\u{f10a9}",
        fields: &[
            f("bar.position", "Position", F::Choice(&["top", "bottom"])),
            f("bar.item_height", "Item height", int(16, 100, 2)),
            f("bar.stripe", "Stripe width (0 = off)", int(0, 40, 1)),
            f("bar.padding", "Padding", int(0, 40, 1)),
            f("bar.spacing", "Spacing", int(0, 40, 1)),
            f("bar.outputs", "Outputs (* = all)", F::List),
            sec("Window buttons"),
            f("bar.window_button.max_width", "Max width", int(48, 600, 4)),
            f("bar.window_button.min_width", "Min width", int(24, 300, 4)),
        ],
    },
    Tab { name: "Bar items", icon: "\u{f0c9}", fields: &[] },
    Tab {
        name: "Clock",
        icon: "\u{f0954}",
        fields: &[
            f("clock.format", "Format", F::Text),
            f("clock.tooltip_format", "Tooltip format", F::Text),
            f("clock.week_start", "Week starts", F::Choice(&["monday", "sunday"])),
            f("clock.week_numbers", "Week numbers", F::Bool),
        ],
    },
    Tab {
        name: "System",
        icon: "\u{f0ee0}",
        fields: &[
            sec("CPU"),
            f("cpu.history", "Graph samples", int(10, 600, 10)),
            f("cpu.fast_ms", "Poll (ms)", int(250, 10_000, 250)),
            f("cpu.slow_ms", "Slow poll (ms)", int(1000, 60_000, 1000)),
            f("cpu.graph_width", "Graph width", int(40, 400, 4)),
            sec("Temperature"),
            f("temperature.sensor", "Sensor", F::Text),
            f("temperature.warn", "Warn (°C)", flt(30.0, 120.0, 1.0)),
            f("temperature.crit", "Critical (°C)", flt(30.0, 120.0, 1.0)),
            sec("Battery"),
            f("battery.warn", "Warn (%)", flt(1.0, 100.0, 1.0)),
            f("battery.crit", "Critical (%)", flt(1.0, 100.0, 1.0)),
            f("battery.notify", "Notify when low", F::Bool),
        ],
    },
    Tab {
        name: "Audio & OSD",
        icon: "\u{f057e}",
        fields: &[
            sec("Volume"),
            f("volume.scroll_step", "Scroll step (%)", int(1, 25, 1)),
            f("volume.max", "Max volume (%)", int(50, 200, 5)),
            sec("On-screen display"),
            f("osd.timeout_ms", "Timeout (ms)", int(200, 10_000, 100)),
            f("osd.offset", "Distance from bottom", flt(0.0, 0.9, 0.05)),
            f("osd.kinds", "Show for", F::Flags(&["volume", "mic", "brightness", "capslock"])),
        ],
    },
    Tab {
        name: "Notifications",
        icon: "\u{f009a}",
        fields: &[
            f("notifications.position", "Position", F::Choice(&["top-left", "top-right", "bottom-left", "bottom-right"])),
            f("notifications.width", "Width", int(200, 1000, 10)),
            f("notifications.max_visible", "Max visible", int(1, 20, 1)),
            f("notifications.default_timeout_ms", "Timeout (ms)", int(1000, 60_000, 500)),
            f("notifications.history", "History size", int(0, 1000, 10)),
            f("notifications.dnd", "Do not disturb", F::Bool),
            f("notifications.muted", "Muted apps", F::Removable("Unmute")),
        ],
    },
    Tab {
        name: "Launcher",
        icon: "\u{f0349}",
        fields: &[
            f("launcher.width", "Width", int(300, 2000, 20)),
            f("launcher.max_results", "Results", int(1, 30, 1)),
            f("launcher.show_actions", "Desktop actions", F::Bool),
            f("launcher.favorites", "Favourites (desktop ids)", F::List),
            sec("Clipboard"),
            f("clipboard.max_items", "History items", int(10, 5000, 10)),
            sec("Passwords"),
            f("pass.store", "Store (empty = default)", F::Text),
            f("pass.type_delay_ms", "Type delay (ms)", int(0, 2000, 50)),
        ],
    },
    Tab {
        name: "Switcher",
        icon: "\u{f04e1}",
        fields: &[
            sec("Alt+Tab"),
            f("switcher.mru", "Recently used order", F::Bool),
            f("switcher.card_min", "Card min width", int(100, 2000, 8)),
            f("switcher.card_max", "Card max width", int(100, 2000, 8)),
            f("switcher.angle", "Tilt (°)", flt(0.0, 80.0, 5.0)),
            f("switcher.side_scale", "Side card scale", flt(0.3, 1.0, 0.05)),
            f("switcher.anim_ms", "Animation (ms)", int(0, 1000, 50)),
            f("switcher.timeout_s", "Auto switch (s)", int(1, 60, 1)),
            sec("Overview"),
            f("overview.columns", "Columns", int(1, 8, 1)),
            f("overview.gap", "Gap", int(0, 100, 2)),
            f("overview.size", "Size (share of screen)", flt(0.3, 1.0, 0.05)),
            f("overview.wallpaper", "Wallpaper (auto = hyprpaper)", F::Text),
        ],
    },
    Tab {
        name: "Claude",
        icon: "\u{f06a9}",
        fields: &[
            f("claude.enabled", "Enabled", F::Bool),
            f("claude.interval_s", "Poll (s)", int(30, 3600, 30)),
            f("claude.auto_refresh_token", "Renew token", F::Bool),
            f("claude.warn", "Warn (%)", flt(1.0, 100.0, 1.0)),
            f("claude.crit", "Critical (%)", flt(1.0, 100.0, 1.0)),
        ],
    },
    Tab {
        name: "Power",
        icon: "\u{f0425}",
        fields: &[
            f("power.lock", "Lock command", F::Text),
            f("power.idle_inhibit_default", "Keep awake at start", F::Bool),
            sec("Commands"),
            f("commands.display_arrange", "Display arrangement", F::Text),
            f("commands.hypr_config", "Hyprland config editor", F::Text),
        ],
    },
];

pub fn field(key: &str) -> Option<&'static Field> {
    TABS.iter().flat_map(|t| t.fields).find(|f| f.key == key)
}

fn decimals(step: f64) -> usize {
    let s = format!("{step}");
    s.split_once('.').map_or(0, |(_, d)| d.len())
}

fn round_to(v: f64, step: f64) -> f64 {
    let d = decimals(step);
    format!("{:.*}", d, (v / step).round() * step).parse().unwrap_or(v)
}

/// Text shown for a value (and prefilled when editing).
pub fn show(kind: F, v: Option<&Val>) -> String {
    match (kind, v) {
        (F::Float { step, .. }, Some(Val::Float(x))) => format!("{:.*}", decimals(step), x),
        (F::Float { step, .. }, Some(Val::Int(x))) => format!("{:.*}", decimals(step), *x as f64),
        (_, Some(Val::Int(x))) => x.to_string(),
        (_, Some(Val::Str(s))) => s.clone(),
        (_, Some(Val::List(l))) => l.join(", "),
        (_, Some(Val::Bool(b))) => b.to_string(),
        (_, Some(Val::Float(x))) => x.to_string(),
        (_, None) => String::new(),
    }
}

/// Parses typed text for a field.
pub fn parse_input(kind: F, s: &str) -> Result<Val, String> {
    let s = s.trim();
    match kind {
        F::Int { min, max, .. } => s.parse::<i64>().map(|v| Val::Int(v.clamp(min, max))).map_err(|_| format!("{s:?} is not a whole number")),
        F::Float { min, max, step } => s
            .replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| Val::Float(round_to(v.clamp(min, max), step)))
            .ok_or_else(|| format!("{s:?} is not a number")),
        F::Color => config::Color::parse(s).map(|_| Val::Str(s.to_owned())).ok_or_else(|| format!("{s:?} is not a colour (#rgb, #rrggbb, #rrggbbaa)")),
        F::List => Ok(Val::List(s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_owned).collect())),
        _ => Ok(Val::Str(s.to_owned())),
    }
}

fn num(v: Option<&Val>) -> f64 {
    match v {
        Some(Val::Int(i)) => *i as f64,
        Some(Val::Float(x)) => *x,
        _ => 0.0,
    }
}

/// Stepper result for `d` steps.
fn stepped(kind: F, v: Option<&Val>, d: i64) -> Val {
    match kind {
        F::Int { min, max, step } => Val::Int(((num(v) as i64) + d * step).clamp(min, max)),
        F::Float { min, max, step } => Val::Float(round_to((num(v) + d as f64 * step).clamp(min, max), step)),
        _ => unreachable!("stepper on non-number"),
    }
}

fn text(u: &mut Ui, s: &str, font: &Font, x: f32, y_mid: f32, col: config::Color, clip: Rect) -> f32 {
    let l = u.lay(s, font);
    let w = l.width;
    u.ops.push(Op::Text(l.clone(), x, y_mid - l.height / 2.0, col, clip));
    w
}

/// Small button with centred text; returns whether hovered.
fn button(u: &mut Ui, r: Rect, label: &str, font: &Font, action: PAction, active: bool) -> bool {
    let t = u.t;
    let hov = u.hit(r, action, None, true);
    let bg = if active { t.accent } else if hov { t.bg_highlight } else { t.bg_dark };
    u.rect(r, Corners::all(6.0), bg);
    if hov && !active {
        u.ops.push(Op::Stroke(r, Corners::all(6.0), 1.0, t.muted));
    }
    let l = u.lay(label, font);
    let x = r.x + ((r.w - l.width) / 2.0).max(6.0);
    u.ops.push(Op::Text(l.clone(), x, r.y + (r.h - l.height) / 2.0, if active { t.fg } else { t.fg_muted }, r.inset(4.0, 0.0)));
    hov
}

/// Editable text box (display, or the edit buffer with a caret).
fn text_box(u: &mut Ui, r: Rect, value: &str, editing: Option<&str>, action: PAction) {
    let t = u.t;
    let hov = u.hit(r, action, None, true);
    u.rect(r, Corners::all(6.0), t.bg_dark);
    let (bw, bc) = if editing.is_some() { (1.5, t.cyan) } else if hov { (1.0, t.accent) } else { (1.0, t.muted) };
    u.ops.push(Op::Stroke(r, Corners::all(6.0), bw, bc));
    let f = u.font.clone();
    let s = editing.unwrap_or(value);
    let l = u.lay(s, &f);
    let inner = r.inset(8.0, 0.0);
    let tx = if editing.is_some() && l.width > inner.w - 4.0 { inner.right() - 4.0 - l.width } else { inner.x };
    let ty = r.y + (r.h - l.height) / 2.0;
    u.ops.push(Op::Text(l.clone(), tx, ty, t.fg, inner));
    if editing.is_some() {
        let cx = if s.is_empty() { inner.x } else { tx + l.width + 1.0 };
        u.rect(Rect::new(cx, ty, 1.5, l.height.max(14.0)), Corners::default(), t.fg);
    }
}

/// Paints a field's control; returns the rows it took (more than one for `Removable`).
fn control(u: &mut Ui, fd: &Field, v: Option<&Val>, st: &State, cx: f32, y: f32) -> usize {
    let t = u.t;
    let r = Rect::new(cx, y + (ROW - CTRL_H) / 2.0, CTRL_W, CTRL_H);
    let small = u.small.clone();
    let editing = (st.editing == Some(fd.key)).then_some(st.input.as_str());
    match fd.kind {
        F::Section => {}
        F::Bool => {
            let on = matches!(v, Some(Val::Bool(true)));
            let tr = Rect::new(r.right() - 46.0, r.y + 2.0, 46.0, 24.0);
            let hov = u.hit(Rect::new(cx - 8.0, y, CTRL_W + 8.0, ROW), PAction::PrefSet(fd.key, Val::Bool(!on)), None, true);
            u.rect(tr, Corners::all(12.0), if on { t.accent } else { t.bg_dark });
            u.ops.push(Op::Stroke(tr, Corners::all(12.0), 1.0, if hov { t.cyan } else { t.muted }));
            let kx = if on { tr.right() - 21.0 } else { tr.x + 3.0 };
            u.rect(Rect::new(kx, tr.y + 3.0, 18.0, 18.0), Corners::all(9.0), if on { t.fg } else { t.fg_muted });
        }
        F::Int { .. } | F::Float { .. } => {
            let bw = 34.0;
            let f = u.icon.clone();
            button(u, Rect::new(r.right() - 2.0 * bw - 110.0 - 8.0, r.y, bw, r.h), "\u{f0374}", &f, PAction::PrefSet(fd.key, stepped(fd.kind, v, -1)), false);
            let vr = Rect::new(r.right() - bw - 110.0 - 4.0, r.y, 110.0, r.h);
            text_box(u, vr, &show(fd.kind, v), editing, PAction::PrefEdit(fd.key));
            button(u, Rect::new(r.right() - bw, r.y, bw, r.h), "\u{f0415}", &f, PAction::PrefSet(fd.key, stepped(fd.kind, v, 1)), false);
        }
        F::Choice(opts) => {
            let cur = show(fd.kind, v);
            let gap = 4.0;
            let w = (CTRL_W - gap * (opts.len() - 1) as f32) / opts.len() as f32;
            for (i, o) in opts.iter().enumerate() {
                let br = Rect::new(cx + i as f32 * (w + gap), r.y, w, r.h);
                button(u, br, o, &small, PAction::PrefSet(fd.key, Val::Str((*o).into())), cur == *o);
            }
        }
        F::Flags(opts) => {
            let cur: Vec<String> = match v {
                Some(Val::List(l)) => l.clone(),
                _ => Vec::new(),
            };
            let gap = 4.0;
            let w = (CTRL_W - gap * (opts.len() - 1) as f32) / opts.len() as f32;
            for (i, o) in opts.iter().enumerate() {
                let on = cur.iter().any(|c| c == o);
                let next: Vec<String> = opts.iter().filter(|x| if **x == *o { !on } else { cur.iter().any(|c| c == *x) }).map(|s| (*s).to_owned()).collect();
                let br = Rect::new(cx + i as f32 * (w + gap), r.y, w, r.h);
                button(u, br, o, &small, PAction::PrefSet(fd.key, Val::List(next)), on);
            }
        }
        F::Color => {
            let s = show(fd.kind, v);
            let sw = Rect::new(cx, r.y, CTRL_H, CTRL_H);
            let col = config::Color::parse(editing.unwrap_or(&s)).or_else(|| config::Color::parse(&s)).unwrap_or(t.bg_dark);
            u.rect(sw, Corners::all(6.0), col);
            u.ops.push(Op::Stroke(sw, Corners::all(6.0), 1.0, t.muted));
            text_box(u, Rect::new(cx + CTRL_H + 8.0, r.y, CTRL_W - CTRL_H - 8.0, r.h), &s, editing, PAction::PrefEdit(fd.key));
        }
        F::Text | F::List => text_box(u, r, &show(fd.kind, v), editing, PAction::PrefEdit(fd.key)),
        F::Removable(verb) => {
            let items: &[String] = match v {
                Some(Val::List(l)) => l,
                _ => &[],
            };
            let font = u.font.clone();
            if items.is_empty() {
                text(u, "None", &font, cx, y + ROW / 2.0, t.fg_muted, r);
                return 1;
            }
            let bw = 90.0;
            for (i, it) in items.iter().enumerate() {
                let ry = r.y + i as f32 * (ROW + 2.0);
                text(u, it, &font, cx, ry + CTRL_H / 2.0, t.fg, Rect::new(cx, ry, CTRL_W - bw - 8.0, CTRL_H));
                let rest: Vec<String> = items.iter().filter(|x| *x != it).cloned().collect();
                button(u, Rect::new(r.right() - bw, ry, bw, CTRL_H), verb, &small, PAction::PrefSet(fd.key, Val::List(rest)), false);
            }
            return items.len();
        }
    }
    1
}

fn items_editor(m: &Model, u: &mut Ui, x: f32, w: f32) {
    let t = u.t;
    let labels = super::content::ITEM_LABELS;
    let label = |k: &str| labels.iter().find(|(key, _)| *key == k).map_or(k.to_owned(), |(_, l)| (*l).to_owned());
    let on: Vec<String> = m.cfg.bar.items.iter().filter(|i| *i != "settings").cloned().collect();
    let off: Vec<&str> = labels.iter().map(|(k, _)| *k).filter(|k| !on.iter().any(|i| i == k)).collect();
    let rows = on.iter().map(|k| (k.as_str(), true)).chain(off.iter().map(|k| (*k, false)));
    let row_h = 31.0;
    let small = u.small.clone();
    let icon = u.icon.clone();
    let font = u.font.clone();
    text(u, "Shown items in bar order (left to right). The settings cog always stays last.", &small, x, u.y + 8.0, t.fg_muted, Rect::new(x, u.y - 4.0, w, 30.0));
    u.y += 22.0;
    for (i, (k, shown)) in rows.enumerate() {
        let r = Rect::new(x - 6.0, u.y, w + 12.0, row_h);
        let hov = u.hit(r, PAction::PrefSet("bar.items", Val::List(crate::app::toggle_item(&m.cfg.bar.items, k))), None, true);
        if hov {
            u.rect(r, Corners::all(6.0), HOVER);
        }
        let mid = r.y + row_h / 2.0;
        let (g, gc) = if shown { ("\u{f0c52}", t.cyan) } else { ("\u{f0131}", t.muted) };
        text(u, g, &icon, x, mid, gc, r);
        text(u, &label(k), &font, x + 30.0, mid, if shown { t.fg } else { t.fg_muted }, r);
        if shown {
            let mv = |d: isize| {
                let mut v = on.clone();
                let j = i as isize + d;
                (j >= 0 && (j as usize) < v.len()).then(|| {
                    v.swap(i, j as usize);
                    v
                })
            };
            let mut bx = r.right() - 8.0 - 26.0;
            for (d, g) in [(1, "\u{f0140}"), (-1, "\u{f0143}")] {
                let br = Rect::new(bx, r.y + 3.0, 26.0, row_h - 6.0);
                if let Some(v) = mv(d) {
                    let hb = u.hit(br, PAction::PrefSet("bar.items", Val::List(v)), None, true);
                    if hb {
                        u.rect(br, Corners::all(5.0), t.bg_highlight);
                    }
                    let l = u.lay(g, &icon);
                    u.ops.push(Op::Text(l.clone(), br.x + (br.w - l.width) / 2.0, br.y + (br.h - l.height) / 2.0, if hb { t.cyan } else { t.fg_muted }, br));
                }
                bx -= 30.0;
            }
        }
        u.y += row_h + 1.0;
    }
}

/// Cards for the built-in and installed themes; a click writes `theme.name`.
fn theme_picker(m: &Model, st: &State, u: &mut Ui, x: f32, w: f32) {
    let t = u.t;
    let (small, font) = (u.small.clone(), u.font.clone());
    let hint = "Colours set in the Colours tab override the theme. Picking a theme clears them.";
    text(u, hint, &small, x, u.y + 8.0, t.fg_muted, Rect::new(x, u.y - 4.0, w, 30.0));
    u.y += 26.0;
    let (cols, gap, card_h) = (2usize, 10.0, 54.0);
    let cw = (w - gap * (cols - 1) as f32) / cols as f32;
    let bottom = H - 48.0;
    for (i, th) in st.themes.iter().enumerate() {
        let r = Rect::new(x + (i % cols) as f32 * (cw + gap), u.y + (i / cols) as f32 * (card_h + gap), cw, card_h);
        if r.bottom() > bottom {
            let more = format!("{} more in the themes folders; use `shell42 msg theme <name>`", st.themes.len() - i);
            text(u, &more, &small, x, bottom + 6.0, t.fg_muted, Rect::new(x, bottom - 4.0, w, 20.0));
            break;
        }
        let active = th.name == m.cfg.theme.name;
        let hov = u.hit(r, PAction::PrefSet("theme.name", Val::Str(th.name.clone())), None, true);
        // Each card is painted in its own theme.
        u.rect(r, Corners::all(8.0), th.bg);
        let (bw, bc) = if active { (2.0, t.cyan) } else if hov { (1.0, t.accent) } else { (1.0, t.muted) };
        u.ops.push(Op::Stroke(r, Corners::all(8.0), bw, bc));
        let inner = r.inset(12.0, 0.0);
        text(u, &th.name, &font, inner.x, r.y + 18.0, th.fg, inner);
        let sw = 14.0;
        let swatches = [th.accent, th.cyan, th.blue, th.green, th.yellow, th.red, th.fg_muted, th.bg_dark];
        for (j, c) in swatches.iter().enumerate() {
            let s = Rect::new(inner.x + j as f32 * (sw + 4.0), r.y + 31.0, sw, sw);
            u.rect(s, Corners::all(3.0), *c);
        }
        if active {
            let icon = u.icon.clone();
            let l = u.lay("\u{f012c}", &icon);
            u.ops.push(Op::Text(l.clone(), r.right() - 12.0 - l.width, r.y + (r.h - l.height) / 2.0, th.fg, r));
        }
    }
}

pub fn build(m: &Model, st: &State, u: &mut Ui) {
    let t = u.t;
    u.pad = 0.0;
    // Sidebar.
    u.rect(Rect::new(0.0, 0.0, SIDE, H), Corners(t.radius, 0.0, 0.0, t.radius), t.bg_dark.with_alpha(0.6));
    let title = u.bold.clone().sized(17.0);
    text(u, "Settings", &title, 20.0, 30.0, t.fg, Rect::new(0.0, 0.0, SIDE, 60.0));
    let (icon, font) = (u.icon.clone(), u.font.clone());
    let mut y = 56.0;
    for (i, tab) in TABS.iter().enumerate() {
        let r = Rect::new(10.0, y, SIDE - 20.0, 32.0);
        let active = st.tab == i;
        let hov = u.hit(r, PAction::PrefTab(i), None, true);
        if active {
            u.rect(r, Corners::all(6.0), t.accent.with_alpha(0.5));
        } else if hov {
            u.rect(r, Corners::all(6.0), HOVER);
        }
        let mid = y + 16.0;
        text(u, tab.icon, &icon, r.x + 10.0, mid, if active { t.cyan } else { t.fg_muted }, r);
        text(u, tab.name, &font, r.x + 40.0, mid, if active { t.fg } else { t.fg_muted }, r);
        y += 34.0;
    }

    // Content.
    let x = SIDE + 24.0;
    let w = W - x - 24.0;
    let tab = &TABS[st.tab.min(TABS.len() - 1)];
    text(u, tab.name, &title, x, 30.0, t.fg, Rect::new(x, 0.0, w, 60.0));
    u.y = 56.0;
    if st.tab == ITEMS_TAB {
        items_editor(m, u, x, w);
    } else if st.tab == THEMES_TAB {
        theme_picker(m, st, u, x, w);
    }
    let cx = x + w - CTRL_W;
    for fd in tab.fields {
        if fd.kind == F::Section {
            u.y += 6.0;
            let b = u.bold.clone();
            text(u, fd.label, &b, x, u.y + 11.0, t.cyan, Rect::new(x, u.y, w, 24.0));
            u.y += 26.0;
            continue;
        }
        let v = config::edit::get(m.cfg, fd.key);
        text(u, fd.label, &font, x, u.y + ROW / 2.0, t.fg, Rect::new(x, u.y, cx - x - 10.0, ROW));
        let rows = control(u, fd, v.as_ref(), st, cx, u.y);
        u.y += rows as f32 * (ROW + 2.0);
    }

    // Footer: errors, else the file and a hint.
    let fy = H - 28.0;
    let small = u.small.clone();
    let clip = Rect::new(x, fy - 12.0, w, 24.0);
    match &st.error {
        Some(e) => {
            text(u, e, &small, x, fy, t.red, clip);
        }
        None => {
            let hint = if st.editing.is_some() { "Enter saves · Esc cancels" } else { "Changes apply at once · Esc closes" };
            let p = config::config_path();
            let home = std::env::var("HOME").unwrap_or_default();
            let p = p.to_string_lossy();
            let p = p.strip_prefix(home.as_str()).map_or(p.to_string(), |r| format!("~{r}"));
            text(u, &format!("{p}  ·  {hint}"), &small, x, fy, t.fg_muted, clip);
        }
    }
    u.y = H - u.pad;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_keys_exist() {
        let c = config::Config::default();
        for tab in TABS {
            for fd in tab.fields.iter().filter(|f| f.kind != F::Section) {
                assert!(config::edit::get(&c, fd.key).is_some(), "{} missing", fd.key);
            }
        }
        assert_eq!(TABS[ITEMS_TAB].name, "Bar items");
        assert_eq!(TABS[THEMES_TAB].name, "Themes");
    }

    #[test]
    fn input_and_steps() {
        assert_eq!(parse_input(int(0, 10, 1), " 42 "), Ok(Val::Int(10)));
        assert!(parse_input(int(0, 10, 1), "x").is_err());
        assert_eq!(parse_input(flt(0.0, 1.0, 0.05), "0,8512"), Ok(Val::Float(0.85)));
        assert_eq!(parse_input(F::List, "a, ,b"), Ok(Val::List(vec!["a".into(), "b".into()])));
        assert!(parse_input(F::Color, "#12").is_err());
        assert_eq!(stepped(flt(0.3, 1.0, 0.05), Some(&Val::Float(0.8500000238)), 1), Val::Float(0.9));
        assert_eq!(stepped(int(24, 120, 2), Some(&Val::Int(120)), 1), Val::Int(120));
        assert_eq!(show(flt(8.0, 32.0, 1.0), Some(&Val::Float(16.0))), "16");
    }
}
