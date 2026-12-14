//! Content of each popup kind (layout follows the QML panel; see docs in the plan).

use super::ui::{Op, ROW_H, Ui};
use super::{Confirm, Kind, PAction, State};
use crate::bar::Model;
use chrono::{Datelike, Local, NaiveDate};
use config::Color;
use services::audio::Class;
use std::rc::Rc;
use ui::{Corners, Pixmap, Rect};

const HEAD: Color = Color::rgba(0xE8, 0xED, 0xF2, 255);
const FILL: Color = Color::rgba(0x54, 0x7A, 0x95, 255);
const CHECK: &str = "\u{f012c}";

pub fn build(kind: &Kind, m: &Model, st: &mut State, u: &mut Ui) {
    match kind {
        Kind::AppMenu => app_menu(m, st, u),
        Kind::AppList => app_list(m, st, u),
        Kind::WindowMenu(addr) => window_menu(m, addr, u),
        Kind::Workspaces => workspaces(m, st, u),
        Kind::Cpu => cpu(m, u),
        Kind::Temperature => temperature(m, u),
        Kind::Claude => claude(m, u),
        Kind::Volume => volume(m, u),
        Kind::Network => network(m, u),
        Kind::Battery => battery(m, u),
        Kind::Smetrics => smetrics(m, st, u),
        Kind::Calendar => calendar(m, st, u),
        Kind::Displays => displays(m, u),
        Kind::Power => power(u),
        Kind::Settings => settings(m, u),
        Kind::Tray(addr) => tray(m, addr, st, u),
        Kind::LabelEdit { class } => label_edit(class, st, u),
        Kind::Confirm(c) => confirm(*c, u),
        Kind::Bluetooth => bluetooth(m, u),
        Kind::Idle => idle(m, u),
        Kind::Tlp => tlp(m, u),
        Kind::Secret(r) => secret(r, st, u),
        Kind::Launcher => super::picker::launcher(m, st, u),
        Kind::Clipboard => super::picker::clipboard(m, st, u),
        Kind::Pass => super::picker::pass(m, st, u),
        Kind::Notifications => crate::notifications::center(m, u),
        Kind::Prefs => super::prefs::build(m, st, u),
    }
}

fn header(u: &mut Ui, s: &str) {
    let f = u.bold.clone();
    let l = u.lay(s, &f);
    let h = l.height;
    u.text_at(l, u.pad, u.y, HEAD);
    u.y += h + 6.0;
}

/// Label left (muted) / value right, small.
fn field(u: &mut Ui, k: &str, v: &str, vcol: Color) {
    if v.is_empty() {
        return;
    }
    u.kv(k, v, vcol);
}

fn icon_named(m: &Model, name: &str, px: u32) -> Option<Rc<Pixmap>> {
    crate::bar::named_icon(m, name, px)
}

// ---------------------------------------------------------------- app menu / app list

fn app_menu(m: &Model, st: &mut State, u: &mut Ui) {
    let t = u.t;
    let left_w = 220.0;
    let saved_w = u.w;
    u.w = left_w;
    u.pad = 8.0;
    u.y = 8.0;
    let mut cats: Vec<(&str, &str, usize)> = Vec::new();
    for (name, glyph, _) in services::apps::CATEGORIES {
        let n = m.apps.iter().filter(|a| services::apps::category(a) == *name).count();
        if n > 0 {
            cats.push((name, glyph, n));
        }
    }
    for (name, glyph, _) in &cats {
        let active = st.category.as_deref() == Some(*name);
        u.row(Some((glyph, if active { t.cyan } else { t.fg })), name, Some(("\u{203a}", t.muted)), PAction::Category((*name).into()), active);
    }
    u.sep();
    // Lock, log out, reboot, shut down.
    let items: [(&str, PAction); 4] = [
        ("\u{f033e}", PAction::Exec(m.cfg.power.lock.clone())),
        ("\u{f0343}", PAction::Open(Kind::Confirm(Confirm::Logout))),
        ("\u{f0709}", PAction::Open(Kind::Confirm(Confirm::Reboot))),
        ("\u{23fb}", PAction::Open(Kind::Confirm(Confirm::Poweroff))),
    ];
    let bw = (u.inner() - 12.0) / 4.0;
    for (i, (g, a)) in items.into_iter().enumerate() {
        let r = Rect::new(u.pad + i as f32 * (bw + 4.0), u.y, bw, 34.0);
        let hov = u.hit(r, a, None, true);
        if hov {
            u.rect(r, Corners::all(6.0), super::ui::HOVER);
        }
        let f = u.icon.clone();
        let l = u.lay(g, &f);
        u.text_at(l.clone(), r.x + (bw - l.width) / 2.0, r.y + (34.0 - l.height) / 2.0, if hov { t.yellow } else { t.fg });
    }
    u.y += 34.0;
    let left_h = u.y;
    u.w = saved_w;

    if let Some(cat) = st.category.clone() {
        let x0 = left_w + 6.0;
        u.rect(Rect::new(left_w, 0.0, 6.0, 20_000.0), Corners::default(), t.bg_dark.with_alpha(0.0));
        u.y = 8.0;
        let saved_pad = u.pad;
        u.pad = x0 + 8.0;
        let inner_w = u.w - x0 - 16.0;
        for app in m.apps.iter().filter(|a| services::apps::category(a) == cat) {
            let r = Rect::new(x0 + 2.0, u.y, inner_w + 12.0, 34.0);
            let hov = u.hit(r, PAction::Launch(app.id.clone()), None, true);
            if hov {
                u.rect(r, Corners::all(6.0), super::ui::HOVER);
            }
            if let Some(pm) = app.icon.as_deref().and_then(|i| icon_named(m, i, 36)) {
                u.image(pm, Rect::new(r.x + 8.0, r.y + 8.0, 18.0, 18.0));
            }
            let f = u.font.clone();
            let l = u.lay(&app.name, &f);
            let clip = Rect::new(r.x + 34.0, r.y, r.w - 42.0, r.h);
            u.ops.push(Op::Text(l.clone(), clip.x, r.y + (34.0 - l.height) / 2.0, t.fg, clip));
            u.y += 34.0;
        }
        u.pad = saved_pad;
        u.y = u.y.max(left_h);
    } else {
        u.y = left_h;
    }
    u.pad = 8.0;
}

fn app_list(m: &Model, st: &State, u: &mut Ui) {
    let t = u.t;
    let cur = m.view.monitors.iter().find(|mo| mo.name == st.output).map(|mo| mo.active_workspace.id).unwrap_or(0);
    let f = u.bold.clone();
    let l = u.lay(&format!("Move to workspace {cur}"), &f);
    let h = l.height;
    u.text_at(l.clone(), (u.w - l.width) / 2.0, u.y, t.fg);
    u.y += h + 4.0;
    u.sep();
    let mut clients: Vec<_> = m.view.clients.iter().filter(|c| c.mapped || !c.title.is_empty() || !c.class.is_empty()).collect();
    clients.sort_by_key(|c| (c.workspace.id < 0, c.workspace.id, c.at[0], c.at[1]));
    if clients.is_empty() {
        u.label("No open windows", t.muted);
    }
    for c in clients {
        let ws = c.workspace.id;
        let special = ws < 0;
        let here = ws == cur;
        let name = if c.class.is_empty() { String::new() } else { m.labels.get(&c.class).unwrap_or(&c.class).to_owned() };
        let label = match (name.is_empty(), c.title.is_empty()) {
            (false, false) => format!("{name} — {}", c.title),
            (false, true) => name,
            (true, false) => c.title.clone(),
            (true, true) => "?".into(),
        };
        let r = Rect::new(u.pad - 6.0, u.y, u.inner() + 12.0, 34.0);
        let sel = hypr::lua_str(&format!("address:{}", c.address));
        let action = if here {
            PAction::Close
        } else {
            PAction::Eval(format!(
                "hl.dispatch(hl.dsp.window.move({{ workspace = {cur}, window = {sel} }})) hl.dispatch(hl.dsp.focus({{ window = {sel} }}))"
            ))
        };
        let hov = u.hit(r, action, None, true);
        if hov {
            u.rect(r, Corners::all(4.0), Color::rgba(255, 255, 255, 20));
        } else if here {
            u.rect(r, Corners::all(4.0), Color::rgba(255, 255, 255, 8));
        }
        let badge = Rect::new(r.x + 6.0, r.y + 7.0, 22.0, 20.0);
        let (bg, fg) = if special { (t.yellow, t.bg_dark) } else if here { (t.blue, t.fg) } else { (t.bg_dark, t.fg) };
        u.rect(badge, Corners::all(4.0), bg);
        let sf = u.small.clone().bold();
        let bl = u.lay(if special { "\u{2726}" } else { "" }, &sf);
        let bl = if special { bl } else { u.lay(&ws.to_string(), &sf) };
        u.text_at(bl.clone(), badge.x + (22.0 - bl.width) / 2.0, badge.y + (20.0 - bl.height) / 2.0, fg);
        let f = u.font.clone();
        let l = u.lay(&label, &f);
        let clip = Rect::new(badge.right() + 8.0, r.y, r.right() - badge.right() - 16.0, r.h);
        u.ops.push(Op::Text(l.clone(), clip.x, r.y + (34.0 - l.height) / 2.0, t.fg, clip));
        u.y += 36.0;
    }
}

// ---------------------------------------------------------------- windows / workspaces

fn window_menu(m: &Model, address: &str, u: &mut Ui) {
    let t = u.t;
    let Some(win) = m.view.clients.iter().find(|c| c.address == address) else {
        u.label("No window", t.fg_muted);
        return;
    };
    u.pad = 10.0;
    u.y = 10.0;
    u.small(&win.title, t.fg_muted);
    if !win.class.is_empty() {
        u.row(Some(("\u{f0455}", t.fg)), "Rename…", None, PAction::Open(Kind::LabelEdit { class: win.class.clone() }), false);
    }
    u.sep();
    u.small("Move to workspace", t.fg_muted);
    let mut ids: Vec<i64> = m.view.workspaces.iter().map(|w| w.id).filter(|id| *id > 0 && *id != win.workspace.id).collect();
    ids.sort_unstable();
    for id in &ids {
        let first = m.view.clients.iter().filter(|c| c.workspace.id == *id).min_by_key(|c| c.focus_history_id);
        let (label, col) = match first {
            Some(c) => (m.labels.display_for(&c.class, &c.title), t.fg),
            None => ("empty".into(), t.fg_muted),
        };
        let a = PAction::MoveWindow { address: win.address.clone(), workspace: *id };
        u.row_ex(Some((&id.to_string(), t.fg)), &label, None, a, None, false, col);
    }
    let all: Vec<i64> = m.view.workspaces.iter().map(|w| w.id).collect();
    let free = (1..).find(|i| !all.contains(i)).unwrap_or(1);
    u.row(Some(("\u{f0415}", t.fg)), "New workspace", None, PAction::MoveWindow { address: win.address.clone(), workspace: free }, false);
    u.sep();
    u.row(Some(("\u{f0156}", t.fg)), "Close window", None, PAction::CloseWindow(win.address.clone()), false);
}

fn workspaces(m: &Model, st: &State, u: &mut Ui) {
    let t = u.t;
    u.pad = 10.0;
    u.y = 10.0;
    header(u, "Workspaces");
    let mut ws: Vec<_> = m.view.workspaces.iter().collect();
    ws.sort_by_key(|w| (w.id < 0, w.id));
    for w in ws {
        let active = m.view.monitors.iter().any(|mo| mo.active_workspace.id == w.id);
        let names: Vec<String> = m
            .view
            .clients
            .iter()
            .filter(|c| c.workspace.id == w.id)
            .take(3)
            .map(|c| m.labels.display_for(&c.class, &c.title))
            .collect();
        let names = if names.is_empty() { "empty".to_owned() } else { names.join(", ") };
        let r = Rect::new(u.pad - 4.0, u.y, u.inner() + 8.0, 40.0);
        let hov = u.hit(r, PAction::Dispatch(format!("hl.dsp.focus({{ workspace = {} }})", w.id)), None, true);
        if hov {
            u.rect(r, Corners::all(6.0), super::ui::HOVER);
        }
        let bf = u.font.clone().bold();
        let idl = u.lay(&if w.id < 0 { "\u{2726}".to_owned() } else { w.id.to_string() }, &bf);
        u.text_at(idl.clone(), r.x + 10.0, r.y + (40.0 - idl.height) / 2.0, if active { t.cyan } else { t.muted });
        let f = u.font.clone();
        let nl = u.lay(&names, &f);
        let sf = u.small.clone();
        let ml = u.lay(&w.monitor, &sf);
        let x = r.x + 40.0;
        let clip = Rect::new(x, r.y, r.right() - x - 24.0, r.h);
        u.ops.push(Op::Text(nl.clone(), x, r.y + 3.0, if active { t.fg } else { t.muted }, clip));
        u.ops.push(Op::Text(ml, x, r.y + 5.0 + nl.height, t.muted, clip));
        if active {
            let dl = u.lay("\u{25cf}", &sf);
            u.text_at(dl.clone(), r.right() - 10.0 - dl.width, r.y + (40.0 - dl.height) / 2.0, t.cyan);
        }
        u.y += 42.0;
    }
    u.sep();
    let r = u.row(Some(("\u{f0570}", t.fg)), "Rearrange windows", None, PAction::Rearrange(st.output.clone()), false);
    let sf = u.small.clone();
    let l = u.lay(&format!("One per workspace on {}", st.output), &sf);
    let x = r.right() - 6.0 - l.width;
    u.ops.push(Op::Text(l.clone(), x, r.y + (ROW_H - l.height) / 2.0, t.fg_muted, r));
}

// ---------------------------------------------------------------- system

fn bar_row(u: &mut Ui, label: &str, frac: f32, value: &str) {
    let t = u.t;
    let sf = u.small.clone();
    let ll = u.lay(label, &sf);
    let vl = u.lay(value, &sf);
    let y = u.y;
    u.text_at(ll.clone(), u.pad, y, t.muted);
    let vx = u.w - u.pad - vl.width;
    u.text_at(vl.clone(), vx, y, t.fg);
    let bx = u.pad + 26.0;
    let bw = (vx - 8.0 - bx).max(10.0);
    let by = y + ll.height / 2.0 - 2.0;
    u.rect(Rect::new(bx, by, bw, 4.0), Corners::all(2.0), t.muted);
    if frac > 0.0 {
        u.rect(Rect::new(bx, by, (bw * frac.clamp(0.0, 1.0)).max(4.0), 4.0), Corners::all(2.0), FILL);
    }
    u.y += ll.height + 3.0;
}

fn gb(kb: u64) -> String {
    format!("{:.1} GB", kb as f64 / 1_048_576.0)
}

fn mb(kb: u64) -> String {
    format!("{:.0} MB", kb as f64 / 1024.0)
}

fn cpu(m: &Model, u: &mut Ui) {
    let t = u.t;
    let s = m.sys;
    if !s.cpu_model.is_empty() {
        u.small(&s.cpu_model, t.fg);
    }
    let sf = u.small.clone();
    let a = u.lay(&format!("{} Threads", s.threads), &sf);
    let b = u.lay(&format!("{:.2} GHz", s.freq_mhz as f32 / 1000.0), &sf);
    let c = u.lay(&format!("{:.0}%", s.cpu * 100.0), &sf.clone().bold());
    let y = u.y;
    u.text_at(a.clone(), u.pad, y, t.fg_muted);
    let cx = u.w - u.pad - c.width;
    u.text_at(c.clone(), cx, y, t.cyan);
    u.text_at(b.clone(), cx - 12.0 - b.width, y, t.fg_muted);
    u.y += a.height + 6.0;
    let hist = |q: &std::collections::VecDeque<f32>| q.iter().copied().collect::<Vec<f32>>();
    let (freq, usage) = crate::bar::cpu_graph_colors(t);
    u.graph(Some((hist(&s.freq_history), freq)), &[(hist(&s.cpu_history), usage)], 48.0);
    if !s.governors.is_empty() {
        u.sep();
        header(u, "Governor");
        for g in &s.governors {
            let cur = *g == s.governor;
            let right = cur.then_some(("\u{25cf}", t.cyan));
            u.row_ex(None, g, right, PAction::Governor(g.clone()), None, false, if cur { t.cyan } else { t.fg });
        }
    }
    u.sep();
    header(u, "CPU Cores");
    for (i, v) in s.per_core.iter().enumerate() {
        bar_row(u, &format!("{i:>2}"), *v, &format!("{:>3.0}%", v * 100.0));
    }
    let mem = &s.mem;
    u.sep();
    header(u, "Memory");
    let used = mem.total.saturating_sub(mem.available);
    u.progress(if mem.total > 0 { used as f32 / mem.total as f32 } else { 0.0 }, FILL, 6.0);
    for (k, v) in [("Total", gb(mem.total)), ("Used", gb(used)), ("Free", gb(mem.free)), ("Available", gb(mem.available)), ("Buffers", mb(mem.buffers)), ("Cached", mb(mem.cached))] {
        u.kv(k, &v, t.fg);
    }
    if mem.swap_total > 0 {
        u.sep();
        header(u, "Swap");
        let su = mem.swap_total.saturating_sub(mem.swap_free);
        u.progress(su as f32 / mem.swap_total as f32, FILL, 6.0);
        for (k, v) in [("Total", gb(mem.swap_total)), ("Used", gb(su)), ("Free", gb(mem.swap_free))] {
            u.kv(k, &v, t.fg);
        }
    }
    u.sep();
    header(u, "Disk");
    u.kv("Read", &services::sys::format_rate(s.disk_read), t.fg);
    u.kv("Write", &services::sys::format_rate(s.disk_write), t.fg);
    u.sep();
    header(u, "Network");
    u.kv("Down", &services::sys::format_rate(s.net_rx), t.fg);
    u.kv("Up", &services::sys::format_rate(s.net_tx), t.fg);
}

fn temperature(m: &Model, u: &mut Ui) {
    let t = u.t;
    header(u, "Temperatures");
    let sel = services::sys::pick_sensor(&m.sys.sensors, Some(&m.cfg.temperature.sensor));
    if m.sys.sensors.is_empty() {
        u.label("No sensors found", t.fg_muted);
    }
    for (i, s) in m.sys.sensors.iter().enumerate() {
        let on = sel == Some(i);
        let hot = s.celsius >= m.cfg.temperature.warn;
        let right = format!("{:.0}°C", s.celsius);
        u.row_ex(
            Some((if on { CHECK } else { " " }, t.cyan)),
            &s.name,
            Some((&right, if hot { t.yellow } else { t.fg })),
            PAction::Sensor(s.name.clone()),
            None,
            false,
            if on { t.fg } else { t.fg_muted },
        );
    }
}

// ---------------------------------------------------------------- claude

fn relative(secs: i64) -> String {
    let d = secs.abs();
    if d < 60 {
        return "just now".into();
    }
    let mins = d / 60;
    let (days, hours) = (mins / 1440, (mins % 1440) / 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h{:02}", mins % 60)
    } else {
        format!("{mins}m")
    }
}

fn claude(m: &Model, u: &mut Ui) {
    use services::claude::{Token, rank};
    let t = u.t;
    let c = m.claude;
    let cfg = &m.cfg.claude;
    let now = Local::now();
    header(u, "Claude Code usage");
    let color = |pct: f64, sev: Option<&str>, bar: bool| match rank(pct, sev, cfg.warn, cfg.crit) {
        2 => t.red,
        1 => t.yellow,
        _ if bar => FILL,
        _ => t.fg,
    };
    for r in &c.limits {
        let reset = r.resets_at.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&Local));
        let expired = reset.is_some_and(|d| d <= now);
        let v = if expired { "—".to_owned() } else { format!("{:.0}%", r.pct) };
        let vcol = if expired { t.muted } else { color(r.pct, r.severity.as_deref(), false) };
        let sf = u.small.clone();
        let kl = u.lay(&r.label, &sf);
        let vl = u.lay(&v, &sf.clone().bold());
        let y = u.y;
        u.text_at(kl.clone(), u.pad, y, t.fg_muted);
        u.text_at(vl.clone(), u.w - u.pad - vl.width, y, vcol);
        u.y += kl.height + 4.0;
        u.progress(if expired { 0.0 } else { (r.pct / 100.0) as f32 }, color(r.pct, r.severity.as_deref(), true), 6.0);
        if let Some(d) = reset {
            let txt = if expired {
                "window elapsed".to_owned()
            } else {
                let fmt = if d.date_naive() == now.date_naive() { "%H:%M" } else { "%a %H:%M" };
                format!("resets in {} · {}", relative((d - now).num_seconds()), d.format(fmt))
            };
            u.small(&txt, t.fg_muted);
        }
        u.y += 2.0;
    }
    u.sep();
    let age = now.timestamp() - c.limits_at.unwrap_or(0);
    let stale = !c.ok || c.limits_at.unwrap_or(0) <= 0 || age > 300;
    let status = match c.token {
        Token::None => "not logged in · run claude to log in".to_owned(),
        _ if c.limits_at.is_none() => c.error.clone().unwrap_or_else(|| "no data yet".into()),
        _ => {
            let at = chrono::DateTime::from_timestamp(c.limits_at.unwrap_or(0), 0).map(|d| d.with_timezone(&Local).format("%H:%M").to_string()).unwrap_or_default();
            let mut s = format!("as of {at}");
            if age >= 60 {
                s += &format!(" ({} ago)", relative(age));
            }
            if let Some(e) = &c.error {
                s += &format!(" · {e}");
            }
            s
        }
    };
    let y = u.y;
    u.small(&status, if stale { t.yellow } else { t.fg_muted });
    if c.token == Token::Expired {
        let x = u.w - u.pad - 14.0;
        u.glyph_button(x, y, "\u{f0450}", t.fg_muted, t.cyan, PAction::ClaudeRefresh);
    }
}

// ---------------------------------------------------------------- audio

fn device_rows(m: &Model, u: &mut Ui, class: Class, default: Option<u32>, on: &str, off: &str) {
    let t = u.t;
    let mut nodes: Vec<_> = m.audio.nodes.iter().filter(|n| n.class == class).collect();
    nodes.sort_by_cached_key(|n| n.description.to_lowercase());
    if nodes.is_empty() {
        u.small("none", t.fg_muted);
    }
    for n in nodes {
        let is_default = default == Some(n.id);
        let sf = if is_default { u.small.clone().bold() } else { u.small.clone() };
        let l = u.lay(&n.description, &sf);
        let h = l.height;
        u.text_at(l, u.pad, u.y, if is_default { t.fg } else { t.fg_muted });
        u.y += h + 8.0;
        device_line(u, n, on, off, Some(is_default));
    }
}

/// Mute button · slider · (default check).
fn device_line(u: &mut Ui, n: &services::audio::Node, on: &str, off: &str, default: Option<bool>) {
    let t = u.t;
    let y = u.y;
    u.glyph_button(u.pad, y - 6.0, if n.mute { off } else { on }, if n.mute { t.muted } else { t.fg }, t.cyan, PAction::Mute { id: n.id });
    let sx = u.pad + 30.0;
    let sw = u.inner() - 30.0 - if default.is_some() { 30.0 } else { 0.0 };
    u.y = y + 2.0;
    u.slider_at(sx, sw, n.volume, FILL, PAction::Volume { id: n.id });
    if let Some(d) = default {
        let a = if d { PAction::None } else { PAction::DefaultNode { id: n.id } };
        u.glyph_button(u.w - u.pad - 18.0, y - 6.0, CHECK, if d { t.cyan } else { t.muted }, t.cyan, a);
    }
    u.y = y + 22.0;
}

fn volume(m: &Model, u: &mut Ui) {
    let a = m.audio;
    header(u, "Output");
    device_rows(m, u, Class::Sink, a.sink().map(|n| n.id), "\u{f057e}", "\u{f075f}");
    u.sep();
    header(u, "Input");
    device_rows(m, u, Class::Source, a.source().map(|n| n.id), "\u{f036c}", "\u{f036d}");
    let streams: Vec<_> = a.nodes.iter().filter(|n| n.class == Class::StreamOut).collect();
    if !streams.is_empty() {
        u.sep();
        header(u, "Applications");
        let t = u.t;
        for n in streams {
            let name = n.app.clone().unwrap_or_else(|| n.description.clone());
            u.small(&name, t.fg_muted);
            u.y += 4.0;
            device_line(u, n, "\u{f057e}", "\u{f075f}", None);
        }
    }
}

// ---------------------------------------------------------------- network

const SWITCH_ON: &str = "\u{f0521}";
const SWITCH_OFF: &str = "\u{f0522}";

/// Clickable 40 px row: icon, name, optional detail, state text right. Returns hover.
#[allow(clippy::too_many_arguments)]
fn status_row(u: &mut Ui, icon: &str, name: &str, detail: Option<&str>, state: &str, on: bool, action: PAction, right: Option<PAction>) {
    let t = u.t;
    let r = Rect::new(u.pad - 4.0, u.y, u.inner() + 8.0, 40.0);
    if u.hit(r, action, right, true) {
        u.rect(r, Corners::all(6.0), super::ui::HOVER);
    }
    let accent = if on { t.cyan } else { t.muted };
    let f = u.icon.clone();
    let il = u.lay(icon, &f);
    u.text_at(il.clone(), r.x + 10.0, r.y + (40.0 - il.height) / 2.0, accent);
    let bf = u.small.clone().bold();
    let sl = u.lay(state, &bf);
    let sx = r.right() - 10.0 - sl.width;
    u.text_at(sl.clone(), sx, r.y + (40.0 - sl.height) / 2.0, accent);
    let mut right_x = sx - 8.0;
    if let Some(d) = detail.filter(|d| !d.is_empty()) {
        let sf = u.small.clone();
        let dl = u.lay(d, &sf);
        right_x -= dl.width;
        u.text_at(dl.clone(), right_x, r.y + (40.0 - dl.height) / 2.0, t.muted);
        right_x -= 8.0;
    }
    let ff = u.font.clone();
    let nl = u.lay(name, &ff);
    let x = r.x + 38.0;
    let clip = Rect::new(x, r.y, (right_x - x).max(0.0), r.h);
    u.ops.push(Op::Text(nl.clone(), x, r.y + (40.0 - nl.height) / 2.0, if on { t.fg } else { t.muted }, clip));
    u.y += 42.0;
}

/// Section header with a switch on the right.
pub fn switch_header(u: &mut Ui, title: &str, on: bool, action: PAction) {
    let t = u.t;
    let f = u.bold.clone();
    let l = u.lay(title, &f);
    let r = Rect::new(u.pad - 4.0, u.y - 4.0, u.inner() + 8.0, l.height + 8.0);
    if u.hit(r, action, None, true) {
        u.rect(r, Corners::all(6.0), super::ui::HOVER);
    }
    u.text_at(l.clone(), u.pad, u.y, HEAD);
    let fi = u.icon.clone();
    let sl = u.lay(if on { SWITCH_ON } else { SWITCH_OFF }, &fi);
    u.text_at(sl.clone(), r.right() - 6.0 - sl.width, u.y + (l.height - sl.height) / 2.0, if on { t.cyan } else { t.muted });
    u.y += l.height + 10.0;
}

fn network(m: &Model, u: &mut Ui) {
    let t = u.t;
    let n = m.net;
    u.pad = 10.0;
    u.y = 10.0;
    let state = |c: &services::network::SavedConn| {
        let act = n.active_by_uuid(&c.uuid);
        (act.is_some_and(|a| a.state == 2), act.is_some_and(|a| a.state == 1), act.map(|a| a.device.clone()).unwrap_or_default())
    };
    let row = |u: &mut Ui, c: &services::network::SavedConn| {
        let (on, busy, dev) = state(c);
        let icon = if c.is_vpn() { "\u{f0582}" } else if c.kind.contains("wireless") { "\u{f0928}" } else { "\u{f0200}" };
        let label = if busy { "…" } else if on { "ON" } else { "OFF" };
        status_row(u, icon, &c.id, on.then_some(dev.as_str()), label, on, PAction::NetToggle { uuid: c.uuid.clone(), up: !on }, None);
    };
    if !n.wifi_device.is_empty() {
        switch_header(u, "Wi-Fi", n.wifi_enabled, PAction::Wifi(!n.wifi_enabled));
        if n.wifi_enabled {
            if n.aps.is_empty() {
                u.small("Scanning…", t.muted);
            }
            for ap in n.aps.iter().take(12) {
                let saved = n.saved_wifi(&ap.ssid);
                let busy = saved.is_some_and(|c| n.active_by_uuid(&c.uuid).is_some_and(|a| a.state == 1));
                let (label, action) = match saved {
                    Some(c) if ap.active => ("ON", PAction::NetToggle { uuid: c.uuid.clone(), up: false }),
                    Some(c) => (if busy { "…" } else { "Saved" }, PAction::NetToggle { uuid: c.uuid.clone(), up: true }),
                    None if ap.enterprise => ("802.1X", PAction::None),
                    None => ("", PAction::Join { ssid: ap.ssid.clone(), ap: ap.path.clone() }),
                };
                let band = if ap.freq >= 5900 { "6G" } else if ap.freq >= 4900 { "5G" } else { "" };
                status_row(u, ap.glyph(), &ap.ssid, Some(band), label, ap.active, action, None);
            }
            u.row(Some(("\u{f0450}", t.fg)), "Rescan", None, PAction::Scan, false);
        }
        u.sep();
    }
    let wired: Vec<_> = n.saved.iter().filter(|c| !c.is_vpn() && !c.kind.contains("wireless")).collect();
    if !wired.is_empty() {
        header(u, "Connections");
        for c in wired {
            row(u, c);
        }
    }
    let vpns: Vec<_> = n.saved.iter().filter(|c| c.is_vpn()).collect();
    if !vpns.is_empty() {
        u.sep();
        header(u, "VPN");
        for c in vpns {
            row(u, c);
        }
    }
}

fn bt_icon(icon: &str) -> &'static str {
    match icon {
        i if i.starts_with("audio-head") => "\u{f02cb}",
        i if i.starts_with("audio") => "\u{f04c3}",
        "input-mouse" => "\u{f037d}",
        "input-keyboard" => "\u{f030c}",
        "input-gaming" => "\u{f0297}",
        i if i.starts_with("phone") => "\u{f011c}",
        "computer" => "\u{f0322}",
        _ => "\u{f00af}",
    }
}

fn bluetooth(m: &Model, u: &mut Ui) {
    use services::bluetooth::BtCmd;
    let t = u.t;
    let b = m.bt;
    u.pad = 10.0;
    u.y = 10.0;
    switch_header(u, "Bluetooth", b.powered, PAction::Bt(BtCmd::Power(!b.powered)));
    if !b.available {
        u.label("No adapter", t.muted);
        return;
    }
    if !b.powered {
        return;
    }
    let paired: Vec<_> = b.devices.iter().filter(|d| d.paired).collect();
    if paired.is_empty() {
        u.small("No paired devices", t.muted);
    }
    for d in paired {
        let bat = d.battery.map(|p| format!("{p}%"));
        let action = PAction::Bt(if d.connected { BtCmd::Disconnect(d.path.clone()) } else { BtCmd::Connect(d.path.clone()) });
        let label = if d.connected { "ON" } else { "OFF" };
        status_row(u, bt_icon(&d.icon), &d.name, bat.as_deref(), label, d.connected, action, Some(PAction::Bt(BtCmd::Remove(d.path.clone()))));
    }
    u.sep();
    let (g, label) = if b.discovering { ("\u{f04db}", "Stop searching") } else { ("\u{f0349}", "Search for devices") };
    u.row(Some((g, t.fg)), label, None, PAction::Bt(BtCmd::Discover(!b.discovering)), false);
    if b.discovering {
        for d in b.devices.iter().filter(|d| !d.paired) {
            status_row(u, bt_icon(&d.icon), &d.name, None, "Pair", false, PAction::Bt(BtCmd::Pair(d.path.clone())), None);
        }
    }
    u.small("Right-click a device to forget it.", t.muted);
}

fn idle(m: &Model, u: &mut Ui) {
    let t = u.t;
    u.pad = 10.0;
    u.y = 10.0;
    switch_header(u, "Keep awake", m.idle, PAction::Idle);
    u.small("Blocks screen blanking and locking.", t.muted);
    let p = m.profiles;
    if p.available {
        u.sep();
        header(u, "Power profile");
        for name in &p.profiles {
            let on = *name == p.active;
            let g = services::profiles::Profiles::glyph(name);
            u.row(Some((g, if on { t.cyan } else { t.fg })), name, on.then_some((CHECK, t.cyan)), PAction::Profile(name.clone()), on);
        }
    }
}

fn tlp(m: &Model, u: &mut Ui) {
    use services::tlp::{Profile, TlpCmd};
    let t = u.t;
    let s = m.tlp;
    header(u, "TLP");
    let src = match s.on_ac {
        Some(true) => "AC",
        Some(false) => "Battery",
        None => "Unknown",
    };
    u.kv("Power source", src, t.fg);
    u.kv("Switching", if s.manual.is_some() { "Pinned" } else { "Automatic" }, t.fg);
    u.sep();
    header(u, "Profile");
    for p in Profile::ALL {
        let on = s.profile == Some(p);
        let g = services::profiles::Profiles::glyph(p.arg());
        u.row(Some((g, if on { t.cyan } else { t.fg })), p.label(), on.then_some((CHECK, t.cyan)), PAction::Tlp(TlpCmd::Profile(p)), on);
    }
    u.sep();
    header(u, "Switching");
    let auto = s.manual.is_none();
    u.row(Some(("\u{f006a}", if auto { t.cyan } else { t.fg })), "Automatic", auto.then_some((CHECK, t.cyan)), PAction::Tlp(TlpCmd::Auto), auto);
    u.row(Some(("\u{f06a5}", t.fg)), "Pin AC profile", None, PAction::Tlp(TlpCmd::Ac), false);
    u.row(Some(("\u{f0079}", t.fg)), "Pin battery profile", None, PAction::Tlp(TlpCmd::Bat), false);
    if m.power.laptop.is_some() {
        u.sep();
        header(u, "Battery");
        u.row(Some(("\u{f0085}", t.fg)), "Charge to 100% once", None, PAction::Tlp(TlpCmd::FullCharge), false);
        u.row(Some(("\u{f062e}", t.fg)), "Restore charge thresholds", None, PAction::Tlp(TlpCmd::SetCharge), false);
    }
    u.small("Changes ask polkit for authorisation.", t.muted);
}

fn secret(r: &services::nm_agent::SecretRequest, st: &State, u: &mut Ui) {
    use services::nm_agent::SecretKind;
    let t = u.t;
    u.pad = 20.0;
    u.y = 20.0;
    let title = match r.kind {
        SecretKind::Vpn => "VPN password",
        SecretKind::Wifi => "Wi-Fi password",
        SecretKind::Eap => "Network login",
    };
    let bf = u.bold.clone().sized(15.0);
    let l = u.lay(title, &bf);
    let h = l.height;
    u.text_at(l, u.pad, u.y, t.fg);
    u.y += h + 8.0;
    u.label(&r.name, t.cyan);
    if r.retry {
        u.small("Authentication failed — check the password.", t.red);
    }
    u.y += 4.0;
    let reveal = st.expanded.contains("reveal");
    let shown = services::nm_agent::Zeroizing::new(if reveal { st.secret.to_string() } else { "•".repeat(st.secret.chars().count()) });
    let y = u.y;
    u.input(&shown, "Password");
    let eye = if reveal { "\u{f0209}" } else { "\u{f0208}" };
    let x = u.pad + u.inner() - 30.0;
    u.glyph_button(x, y + 9.0, eye, t.muted, t.fg, PAction::Reveal);
    u.small("Sent to NetworkManager only; stored per its settings.", t.muted);
    u.y += 6.0;
    u.buttons(&[("Cancel", PAction::Close, t.fg, None), ("Connect", PAction::SecretSubmit, t.blue, None)]);
    u.y += 6.0;
}

// ---------------------------------------------------------------- battery

fn level_color(t: &config::Theme, pct: f64) -> Color {
    if pct < 0.0 {
        t.fg_muted
    } else if pct <= 10.0 {
        t.red
    } else if pct <= 20.0 {
        t.yellow
    } else {
        t.fg
    }
}

fn duration_text(secs: i64) -> String {
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if h > 0 { format!("{h} h {m} min") } else { format!("{m} min") }
}

fn device_glyph(kind: u32) -> &'static str {
    match kind {
        5 => "\u{f037d}",
        6 => "\u{f030c}",
        17 | 18 => "\u{f02cb}",
        19 => "\u{f04c3}",
        12 => "\u{f0297}",
        8 => "\u{f03f2}",
        13 => "\u{f04f6}",
        20 => "\u{f03ea}",
        22 => "\u{f07f8}",
        24 => "\u{f0589}",
        3 => "\u{f06a5}",
        _ => "\u{f00af}",
    }
}

fn battery(m: &Model, u: &mut Ui) {
    use services::power::ChargeState as S;
    let t = u.t;
    let p = m.power;
    if let Some(b) = &p.laptop {
        let bf = u.bold.clone();
        let hl = u.lay("Battery", &bf);
        let pl = u.lay(&format!("{:.0}%", b.percentage), &bf);
        let y = u.y;
        u.text_at(hl.clone(), u.pad, y, HEAD);
        u.text_at(pl.clone(), u.w - u.pad - pl.width, y, level_color(t, b.percentage));
        u.y += hl.height + 6.0;
        let fill = if b.percentage <= 10.0 { t.red } else if b.percentage <= 20.0 { t.yellow } else { FILL };
        u.progress((b.percentage / 100.0) as f32, fill, 6.0);
        let state = match b.state {
            S::Charging => "Charging",
            S::Discharging => "Discharging",
            S::Empty => "Empty",
            S::Full => "Full",
            S::PendingCharge => "Not charging",
            S::PendingDischarge => "Waiting to discharge",
            S::Unknown => "Unknown",
        };
        let mut parts = vec![state.to_owned(), if p.on_battery { "on battery" } else { "on AC" }.to_owned()];
        if b.state == S::Charging && b.time_to_full > 0 {
            parts.push(format!("{} until full", duration_text(b.time_to_full)));
        } else if b.state == S::Discharging && b.time_to_empty > 0 {
            parts.push(format!("{} until empty", duration_text(b.time_to_empty)));
        }
        u.small(&parts.join(" · "), t.fg_muted);
        u.y += 4.0;
        let rate_label = if b.state == S::Charging { "Charge rate" } else { "Power draw" };
        field(u, rate_label, &if b.energy_rate > 0.0 { format!("{:.1} W", b.energy_rate) } else { String::new() }, t.fg);
        field(u, "Energy", &format!("{:.1} / {:.1} Wh", b.energy, b.energy_full), t.fg);
        if b.capacity > 0.0 {
            let design = if b.energy_full_design > 0.0 { format!(" of {:.1} Wh design", b.energy_full_design) } else { String::new() };
            field(u, "Health", &format!("{:.0} %{design}", b.capacity), t.fg);
        }
        if b.voltage > 0.0 {
            field(u, "Voltage", &format!("{:.2} V", b.voltage), t.fg);
        }
        let tech = match b.technology {
            1 => "Lithium ion",
            2 => "Lithium polymer",
            3 => "Lithium iron phosphate",
            4 => "Lead acid",
            5 => "Nickel cadmium",
            6 => "Nickel metal hydride",
            _ => "",
        };
        field(u, "Technology", tech, t.fg);
        field(u, "Model", &b.model, t.fg);
        u.sep();
    }
    header(u, "Devices");
    // Bolt devices: an offline one is dropped when UPower reports the same model.
    let bolt: Vec<_> = m
        .logi
        .devices
        .iter()
        .filter(|d| d.online || !p.peripherals.iter().any(|x| x.model == d.name))
        .collect();
    if p.peripherals.is_empty() && bolt.is_empty() {
        u.small("No device reports a battery", t.fg_muted);
    }
    if m.logi.no_access {
        u.small("Logi Bolt receiver found, but its batteries are unreadable without dist/udev/70-shell42-logitech.rules installed.", t.fg_muted);
    }
    for d in &bolt {
        let state = if d.online {
            capitalise(&d.state)
        } else {
            let seen = chrono::DateTime::from_timestamp(d.seen, 0).map(|x| x.with_timezone(&Local).format("%H:%M").to_string()).unwrap_or_default();
            format!("Offline · seen {seen}")
        };
        let pct = format!("{}{}%", if d.approx { "~" } else { "" }, d.pct);
        device_entry(u, d.glyph(), &d.name, &format!("Logi Bolt · {state}"), &pct, d.pct as f64, d.online);
    }
    for d in &p.peripherals {
        let source = if d.native_path.contains("/org/bluez") || d.native_path.starts_with("bluez") {
            "Bluetooth"
        } else if d.native_path.contains("hidpp") {
            "Logitech receiver"
        } else if d.native_path.contains("hid-") {
            "USB receiver"
        } else {
            ""
        };
        let model = if d.model.is_empty() { "Device" } else { &d.model };
        device_entry(u, device_glyph(d.kind), model, source, &format!("{:.0}%", d.percentage), d.percentage, true);
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Glyph · model · source/state · percentage, with a level bar below.
fn device_entry(u: &mut Ui, glyph: &str, model: &str, source: &str, pct_text: &str, pct: f64, online: bool) {
    let t = u.t;
    let dim = |c: Color| if online { c } else { c.with_alpha(0.55 * c.a as f32 / 255.0) };
    let f = u.icon.clone();
    let gl = u.lay(glyph, &f);
    let sf = u.small.clone();
    let ml = u.lay(model, &sf);
    let src = u.lay(source, &sf);
    let pl = u.lay(pct_text, &sf.clone().bold());
    let y = u.y;
    u.text_at(gl.clone(), u.pad, y, dim(t.fg));
    u.text_at(ml.clone(), u.pad + 28.0, y + 2.0, dim(t.fg));
    let px = u.w - u.pad - pl.width;
    let sx = u.pad + 36.0 + ml.width;
    u.ops.push(Op::Text(src.clone(), sx, y + 2.0, dim(t.fg_muted), Rect::new(sx, y, (px - 8.0 - sx).max(0.0), 30.0)));
    u.text_at(pl.clone(), px, y + 2.0, dim(level_color(t, pct)));
    u.y += gl.height.max(ml.height) + 4.0;
    let fill = if pct <= 10.0 { t.red } else if pct <= 20.0 { t.yellow } else { FILL };
    let r = Rect::new(u.pad + 28.0, u.y, u.inner() - 28.0, 4.0);
    u.rect(r, Corners::all(2.0), dim(t.muted));
    u.rect(Rect::new(r.x, r.y, (r.w * (pct / 100.0) as f32).max(4.0), 4.0), Corners::all(2.0), dim(fill));
    u.y += 10.0;
}

// ---------------------------------------------------------------- smetrics

fn usage_color(t: &config::Theme, pct: f64) -> Color {
    if pct >= 90.0 {
        t.red
    } else if pct >= 75.0 {
        t.yellow
    } else {
        t.cyan
    }
}

fn severity_color(t: &config::Theme, s: Option<&str>) -> Color {
    match s {
        Some("critical") => t.red,
        Some("warning") => t.yellow,
        Some("info") => t.blue,
        _ => t.fg,
    }
}

fn meter(u: &mut Ui, label: &str, detail: &str, pct: f64) {
    let t = u.t;
    let sf = u.small.clone();
    let ll = u.lay(label, &sf);
    let dl = u.lay(detail, &sf);
    let pl = u.lay(&format!("{pct:.0}%"), &sf.clone().bold());
    let y = u.y;
    u.text_at(ll.clone(), u.pad, y, t.fg);
    let px = u.w - u.pad - pl.width;
    u.text_at(pl.clone(), px, y, usage_color(t, pct));
    u.text_at(dl.clone(), px - 10.0 - dl.width, y, t.fg_muted);
    u.y += ll.height + 3.0;
    u.progress((pct / 100.0) as f32, usage_color(t, pct), 4.0);
}

/// Desktop entry of the attack-intel dashboard.
const SMETRICS_GUI: &str = "smetrics-gui.desktop";

fn smetrics(m: &Model, st: &State, u: &mut Ui) {
    use serde_json::Value;
    let t = u.t;
    let sm = m.smetrics;
    let gui = m.apps.iter().any(|a| a.id == SMETRICS_GUI);
    let fb = |b: f64| services::sys::format_bytes(b);
    header(u, "Servers");
    let mut servers: Vec<_> = sm.servers.iter().filter(|s| s.status != "inactive").collect();
    servers.extend(sm.servers.iter().filter(|s| s.status == "inactive"));
    let single = sm.servers.len() == 1;
    for (i, srv) in servers.into_iter().enumerate() {
        if i > 0 {
            u.sep();
        }
        let paused = srv.status == "inactive";
        let up = srv.status == "connected";
        let expanded = st.expanded.contains(&srv.name) != single;
        let r = Rect::new(u.pad - 6.0, u.y, u.inner() + 12.0, 30.0);
        let hov = u.hit(r, PAction::Expand(srv.name.clone()), None, true);
        if hov {
            u.rect(r, Corners::all(6.0), t.bg_highlight);
        }
        let cy = r.y + 15.0;
        let dot = Rect::new(r.x + 6.0, cy - 4.0, 8.0, 8.0);
        if paused {
            u.ops.push(Op::Stroke(dot, Corners::all(4.0), 1.5, t.fg_muted));
        } else {
            let c = if up { severity_color(t, srv.max_severity.as_deref()) } else { t.fg_muted };
            u.rect(dot, Corners::all(4.0), c);
        }
        let topic = |k: &str| srv.topics.get(k).unwrap_or(&Value::Null);
        let pct = |v: &Value| v.as_f64().unwrap_or(0.0);
        let (status, scol) = if paused {
            ("paused".to_owned(), t.fg_muted)
        } else if !sm.connected {
            ("—".to_owned(), t.fg_muted)
        } else if up {
            (format!("CPU {:.0}% · MEM {:.0}%", pct(&topic("cpu")["total"]), pct(&topic("mem")["used_pct"])), t.fg_muted)
        } else {
            (srv.status.replace('_', " "), t.yellow)
        };
        // Right side: health, reconnect, chevron.
        let f = u.icon.clone();
        let chev = u.lay(if expanded { "\u{f0140}" } else { "\u{f0142}" }, &f);
        let mut rx = r.right() - 6.0 - chev.width;
        u.text_at(chev.clone(), rx, cy - chev.height / 2.0, t.fg_muted);
        if !paused {
            rx -= 24.0;
            u.glyph_button(rx, cy - chev.height / 2.0, "\u{f0450}", t.fg_muted, t.cyan, PAction::Reconnect(srv.name.clone()));
        }
        if up {
            let sf = u.small.clone();
            let (txt, c) = if srv.alert_count > 0 {
                (format!("\u{f0026} {}", srv.alert_count), severity_color(t, srv.max_severity.as_deref()))
            } else {
                (CHECK.to_owned(), t.green)
            };
            let hl = u.lay(&txt, &sf);
            rx -= 8.0 + hl.width;
            u.text_at(hl.clone(), rx, cy - hl.height / 2.0, c);
        }
        let bf = u.font.clone().bold();
        let nl = u.lay(&srv.name, &bf);
        let sf = u.small.clone();
        let sl = u.lay(&status, &sf);
        let nx = dot.right() + 8.0;
        let clip = Rect::new(nx, r.y, (rx - 8.0 - nx).max(0.0), r.h);
        u.ops.push(Op::Text(nl.clone(), nx, cy - nl.height / 2.0, if paused { t.fg_muted } else { HEAD }, clip));
        u.ops.push(Op::Text(sl.clone(), nx + nl.width + 8.0, cy - sl.height / 2.0, scol, clip));
        u.y += 34.0;
        if !expanded || paused {
            continue;
        }
        // Body.
        let info = &srv.info;
        let line = if up {
            let mut p = Vec::new();
            if let Some(k) = info["kernel"].as_str() {
                p.push(k.to_owned());
            }
            if let Some(v) = info["version"].as_str() {
                p.push(format!("smetricsd {v}"));
            }
            p.join(" · ")
        } else {
            [srv.status.replace('_', " "), srv.last_error.clone().unwrap_or_default()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
        };
        if !line.is_empty() {
            u.small(&line, if up { t.fg_muted } else { t.yellow });
        }
        if gui && up && srv.intel {
            u.row(Some(("\u{f0483}", t.cyan)), "Open attack intel", None, PAction::Launch(SMETRICS_GUI.into()), false);
        }
        let mut alerts = srv.alerts.clone();
        alerts.sort_by_key(|a| std::cmp::Reverse(services::smetrics::severity_rank(a["severity"].as_str())));
        for a in &alerts {
            let c = severity_color(t, a["severity"].as_str());
            let y = u.y;
            u.rect(Rect::new(u.pad, y + 5.0, 6.0, 6.0), Corners::all(3.0), c);
            u.pad += 12.0;
            u.small(a["title"].as_str().unwrap_or("alert"), c);
            if let Some(b) = a["body"].as_str().filter(|b| !b.is_empty()) {
                u.small(b, t.fg_muted);
            }
            u.pad -= 12.0;
        }
        let cpu = topic("cpu");
        if cpu.is_object() {
            let load: Vec<String> = cpu["load"].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|l| format!("{l:.2}")).collect();
            let cores = cpu["cores"].as_array().map_or(String::new(), |c| format!(" · {} cores", c.len()));
            meter(u, "CPU", &format!("load {}{cores}", load.join(" ")), pct(&cpu["total"]));
        }
        let mem = topic("mem");
        if mem.is_object() {
            let total = pct(&mem["total_kb"]);
            let used = total - pct(&mem["avail_kb"]);
            meter(u, "Memory", &format!("{} / {}", fb(used * 1024.0), fb(total * 1024.0)), pct(&mem["used_pct"]));
            if pct(&mem["swap_total_kb"]) > 0.0 {
                meter(u, "Swap", &fb(pct(&mem["swap_total_kb"]) * 1024.0), pct(&mem["swap_used_pct"]));
            }
        }
        let small_head = |u: &mut Ui, s: &str| {
            u.y += 4.0;
            let sf = u.small.clone().bold();
            let l = u.lay(s, &sf);
            let h = l.height;
            u.text_at(l, u.pad, u.y, t.fg_muted);
            u.y += h + 3.0;
        };
        let nets: Vec<&Value> = topic("net").as_array().into_iter().flatten().filter(|n| n["up"].as_bool() == Some(true) && n["iface"] != "lo").collect();
        if !nets.is_empty() {
            small_head(u, "NETWORK");
            for n in nets {
                u.kv(n["iface"].as_str().unwrap_or("?"), &format!("↓ {}  ↑ {}", services::sys::format_rate(pct(&n["rx_bps"])), services::sys::format_rate(pct(&n["tx_bps"]))), t.cyan);
            }
        }
        let disks = topic("disk").as_array().cloned().unwrap_or_default();
        if !disks.is_empty() {
            small_head(u, "DISKS");
            for d in &disks {
                meter(u, d["mount"].as_str().unwrap_or("?"), &format!("{} free / {}", fb(pct(&d["avail"])), fb(pct(&d["total"]))), pct(&d["used_pct"]));
            }
        }
        let temps = topic("temps").as_array().cloned().unwrap_or_default();
        if !temps.is_empty() {
            small_head(u, "TEMPERATURES");
            let chips: Vec<String> = temps
                .iter()
                .map(|x| {
                    let label = x["label"].as_str().unwrap_or("?");
                    let label = label.rsplit('/').next().unwrap_or(label);
                    format!("{label} {:.0}°", pct(&x["c"]))
                })
                .collect();
            u.small(&chips.join("   "), t.fg);
        }
        let procs = topic("procs").as_array().cloned().unwrap_or_default();
        if !procs.is_empty() {
            small_head(u, "TOP PROCESSES");
            for p in procs.iter().take(5) {
                u.kv(p["comm"].as_str().unwrap_or("?"), &format!("{}  {:.1}%", fb(pct(&p["rss_kb"]) * 1024.0), pct(&p["cpu"])), t.fg);
            }
        }
    }
    if !sm.connected {
        u.small("smetrics daemon not reachable — systemctl --user status smetrics", t.yellow);
    } else if sm.servers.is_empty() {
        u.small("no servers configured in ~/.config/smetrics/client.toml", t.yellow);
    }
}

// ---------------------------------------------------------------- calendar

fn calendar(m: &Model, st: &State, u: &mut Ui) {
    let t = u.t;
    let sunday = m.cfg.clock.week_start == config::Weekday::Sunday;
    let weeks = m.cfg.clock.week_numbers;
    let today = Local::now().date_naive();
    let first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).expect("valid date");
    let view = if st.month >= 0 {
        first.checked_add_months(chrono::Months::new(st.month as u32))
    } else {
        first.checked_sub_months(chrono::Months::new(st.month.unsigned_abs()))
    }
    .unwrap_or(first);
    let f = u.font.clone();
    let l = u.lay(&today.format("%A, %-d %B %Y").to_string(), &f);
    let h = l.height;
    u.text_at(l.clone(), (u.w - l.width) / 2.0, u.y, t.fg);
    u.y += h + 2.0;
    u.sep();
    let y = u.y;
    u.glyph_button(u.pad, y, "\u{f0141}", t.fg, t.cyan, PAction::Month(-1));
    u.glyph_button(u.w - u.pad - 16.0, y, "\u{f0142}", t.fg, t.cyan, PAction::Month(1));
    let bf = u.bold.clone();
    let ml = u.lay(&view.format("%B %Y").to_string(), &bf);
    let mr = Rect::new((u.w - ml.width) / 2.0 - 6.0, y - 2.0, ml.width + 12.0, ml.height + 4.0);
    u.hit(mr, PAction::Month(0), None, false);
    u.text_at(ml.clone(), mr.x + 6.0, y, HEAD);
    u.y += ml.height + 8.0;
    let wk_w = if weeks { 26.0 } else { 0.0 };
    let x0 = u.pad + wk_w;
    let cw = (u.inner() - wk_w) / 7.0;
    let sf = u.small.clone().bold();
    let names = if sunday { ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"] } else { ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] };
    for (i, n) in names.iter().enumerate() {
        let l = u.lay(n, &sf);
        u.text_at(l.clone(), x0 + cw * i as f32 + (cw - l.width) / 2.0, u.y, t.muted);
    }
    u.y += 20.0;
    let offset = if sunday { view.weekday().num_days_from_sunday() } else { view.weekday().num_days_from_monday() };
    let days = days_in_month(view);
    let rows = (offset + days).div_ceil(7);
    let df = u.small.clone();
    for row in 0..rows {
        let ry = u.y + row as f32 * 28.0;
        if weeks {
            // ISO week of the row's Thursday-ish anchor: use the first real day in the row.
            let d0 = (row * 7) as i64 - offset as i64 + 1;
            let d = view + chrono::Duration::days(d0.clamp(1, days as i64) - 1);
            let l = u.lay(&d.iso_week().week().to_string(), &df);
            u.text_at(l.clone(), u.pad + (wk_w - l.width) / 2.0 - 4.0, ry + (26.0 - l.height) / 2.0, t.muted);
        }
        for col in 0..7 {
            let day = (row * 7 + col) as i64 - offset as i64 + 1;
            if day < 1 || day > days as i64 {
                continue;
            }
            let r = Rect::new(x0 + cw * col as f32, ry, cw, 26.0);
            let is_today = view.year() == today.year() && view.month() == today.month() && day as u32 == today.day();
            if is_today {
                u.rect(r.inset(2.0, 0.0), Corners::all(4.0), t.blue);
            }
            let f = if is_today { df.clone().bold() } else { df.clone() };
            let l = u.lay(&day.to_string(), &f);
            u.text_at(l.clone(), r.x + (cw - l.width) / 2.0, r.y + (26.0 - l.height) / 2.0, if is_today { t.bg } else { t.fg });
        }
    }
    u.y += rows as f32 * 28.0;
}

fn days_in_month(d: NaiveDate) -> u32 {
    let next = d.checked_add_months(chrono::Months::new(1)).unwrap_or(d);
    (next - d).num_days() as u32
}

// ---------------------------------------------------------------- displays

/// Scales Hyprland accepts for a mode: n/120 with 60 ≤ n ≤ 360 dividing both axes.
pub fn scale_valid(w: i32, h: i32, n: i32) -> bool {
    (60..=360).contains(&n) && (w * 120) % n == 0 && (h * 120) % n == 0
}

pub fn step_scale(w: i32, h: i32, scale: f64, dir: i32) -> Option<f32> {
    let mut n = (scale * 120.0).round() as i32 + dir;
    while (60..=360).contains(&n) {
        if scale_valid(w, h, n) {
            return Some(n as f32 / 120.0);
        }
        n += dir;
    }
    None
}

fn displays(m: &Model, u: &mut Ui) {
    let t = u.t;
    u.pad = 10.0;
    u.y = 10.0;
    for mo in &m.view.monitors {
        let on = !mo.disabled;
        let top = u.y;
        let f = u.icon.clone();
        let il = u.lay("\u{f0379}", &f);
        u.text_at(il.clone(), u.pad, top + (40.0 - il.height) / 2.0, if on { t.cyan } else { t.muted });
        let bx = u.w - u.pad - 32.0;
        let solo = u.hit(Rect::new(bx, top + 4.0, 32.0, 32.0), PAction::Solo(mo.name.clone()), None, true);
        let tog = u.hit(Rect::new(bx - 36.0, top + 4.0, 32.0, 32.0), PAction::ToggleOutput { output: mo.name.clone(), enable: !on }, None, true);
        for (hov, x, g, c) in [(tog, bx - 36.0, "\u{23fb}", if on { t.cyan } else { t.muted }), (solo, bx, "\u{f10ac}", t.fg)] {
            let r = Rect::new(x, top + 4.0, 32.0, 32.0);
            if hov {
                u.rect(r, Corners::all(6.0), Color::rgba(255, 255, 255, 31));
            }
            let l = u.lay(g, &f);
            u.text_at(l.clone(), r.x + (32.0 - l.width) / 2.0, r.y + (32.0 - l.height) / 2.0, c);
        }
        let ff = u.font.clone();
        let sf = u.small.clone();
        let desc = if mo.description.is_empty() { &mo.name } else { &mo.description };
        let dl = u.lay(desc, &ff);
        let nl = u.lay(&mo.name, &sf);
        let x = u.pad + 28.0;
        let clip = Rect::new(x, top, bx - 40.0 - x, 40.0);
        u.ops.push(Op::Text(dl.clone(), x, top + 3.0, if on { t.fg } else { t.muted }, clip));
        u.ops.push(Op::Text(nl, x, top + 5.0 + dl.height, t.muted, clip));
        u.y = top + 42.0;
        if on {
            let y = u.y;
            let sl = u.lay("Scale", &sf);
            u.text_at(sl.clone(), u.pad + 28.0, y + 3.0, t.fg_muted);
            let s = mo.scale;
            let logical = format!("{}×{}", (mo.width as f64 / s).round(), (mo.height as f64 / s).round());
            let minus = step_scale(mo.width, mo.height, s, -1);
            let plus = step_scale(mo.width, mo.height, s, 1);
            let px = u.w - u.pad - 22.0;
            let vx = px - 52.0;
            let mx = vx - 26.0;
            let btn = |u: &mut Ui, x: f32, w: f32, label: &str, target: Option<f32>, col: Color| {
                let r = Rect::new(x, y, w, 22.0);
                let a = target.map_or(PAction::None, |sc| PAction::SetScale { output: mo.name.clone(), scale: sc });
                let hov = u.hit(r, a, None, target.is_some());
                if hov && target.is_some() {
                    u.rect(r, Corners::all(5.0), Color::rgba(255, 255, 255, 31));
                }
                let f = u.small.clone();
                let l = u.lay(label, &f);
                u.text_at(l.clone(), x + (w - l.width) / 2.0, y + (22.0 - l.height) / 2.0, if target.is_some() { col } else { t.muted });
            };
            btn(u, mx, 22.0, "\u{2212}", minus, t.fg);
            btn(u, vx, 48.0, &format!("{}×", (s * 1000.0).round() / 1000.0), Some(1.0), t.cyan);
            btn(u, px, 22.0, "+", plus, t.fg);
            let ll = u.lay(&logical, &sf);
            u.text_at(ll.clone(), mx - 8.0 - ll.width, y + 3.0, t.muted);
            u.y = y + 30.0;
        }
    }
    if crate::popup::on_path("nwg-displays") {
        u.sep();
        u.row(Some(("\u{f037a}", t.cyan)), "Arrange displays", None, PAction::Exec(m.cfg.commands.display_arrange.clone()), false);
    }
}

// ---------------------------------------------------------------- power / settings / dialogs

fn power(u: &mut Ui) {
    let t = u.t;
    u.pad = 10.0;
    u.y = 10.0;
    u.row(Some(("\u{f033e}", t.fg)), "Lock Screen", None, PAction::Lock, false);
    u.row(Some(("\u{f0343}", t.fg)), "Log Out", None, PAction::Open(Kind::Confirm(Confirm::Logout)), false);
    u.row(Some(("\u{f0709}", t.fg)), "Reboot", None, PAction::Open(Kind::Confirm(Confirm::Reboot)), false);
    u.row(Some(("\u{23fb}", t.fg)), "Shut Down", None, PAction::Open(Kind::Confirm(Confirm::Poweroff)), false);
}

/// Bar items the settings menu can toggle, with labels.
pub const ITEM_LABELS: &[(&str, &str)] = &[
    ("app_menu", "App menu"),
    ("workspace", "Current workspace"),
    ("windows", "Window buttons"),
    ("tray", "System tray"),
    ("cpu", "CPU"),
    ("temperature", "Temperature"),
    ("claude", "Claude usage"),
    ("volume", "Volume"),
    ("network", "Network"),
    ("bluetooth", "Bluetooth"),
    ("battery", "Battery"),
    ("tlp", "TLP power"),
    ("smetrics", "Server metrics"),
    ("notifications", "Notifications"),
    ("idle", "Keep awake"),
    ("clock", "Clock"),
    ("workspace_menu", "Workspace menu"),
    ("displays", "Displays"),
    ("power", "Power"),
];

fn settings(m: &Model, u: &mut Ui) {
    let t = u.t;
    header(u, "Settings");
    u.small("Panel items", t.fg_muted);
    for (key, label) in ITEM_LABELS {
        let on = m.cfg.bar.items.iter().any(|i| i == key);
        u.row_ex(Some((if on { CHECK } else { " " }, t.cyan)), label, None, PAction::ToggleItem((*key).into()), None, false, if on { t.fg } else { t.fg_muted });
    }
    if crate::popup::on_path(&m.cfg.commands.hypr_config) {
        u.sep();
        u.small("Configuration", t.fg_muted);
        u.row(Some(("\u{f0ad}", t.cyan)), "Hyprland config", None, PAction::Exec(m.cfg.commands.hypr_config.clone()), false);
    }
    u.row(Some(("\u{f0493}", t.cyan)), "All settings…", None, PAction::Open(Kind::Prefs), false);
    u.row(Some(("\u{f0450}", t.cyan)), "Reload shell config", None, PAction::ReloadConfig, false);
}

fn tray(m: &Model, addr: &str, st: &State, u: &mut Ui) {
    use services::tray::menu::{MenuItem, MenuType, ToggleState, ToggleType};
    let t = u.t;
    u.pad = 10.0;
    u.y = 10.0;
    let Some(it) = m.tray.iter().find(|i| i.address == addr) else {
        u.label("Item gone", t.fg_muted);
        return;
    };
    if let Some(title) = it.title.as_deref().filter(|s| !s.is_empty()) {
        u.small(title, t.fg_muted);
    }
    let Some(menu) = &it.menu else {
        u.label("No menu", t.fg_muted);
        return;
    };
    let path = it.menu_path.clone().unwrap_or_default();
    fn walk(u: &mut Ui, items: &[MenuItem], depth: f32, addr: &str, path: &str, st: &State) {
        let t = u.t;
        for mi in items.iter().filter(|i| i.visible) {
            if mi.menu_type == MenuType::Separator {
                u.sep();
                continue;
            }
            let label = mi.label.clone().unwrap_or_default().replace('_', "");
            let check = match (mi.toggle_type, mi.toggle_state) {
                (ToggleType::Checkmark | ToggleType::Radio, ToggleState::On) => Some((CHECK, t.cyan)),
                (ToggleType::Checkmark | ToggleType::Radio, _) => Some((" ", t.cyan)),
                _ => None,
            };
            let has_sub = !mi.submenu.is_empty();
            let open = st.expanded.contains(&mi.id.to_string());
            let action = if !mi.enabled {
                PAction::None
            } else if has_sub {
                PAction::Expand(mi.id.to_string())
            } else {
                PAction::TrayItem { address: addr.into(), menu_path: path.into(), id: mi.id }
            };
            let right = has_sub.then_some((if open { "\u{f0140}" } else { "\u{f0142}" }, t.fg_muted));
            u.pad += depth;
            u.row_ex(check, &label, right, action, None, false, if mi.enabled { t.fg } else { t.muted });
            u.pad -= depth;
            if has_sub && open {
                walk(u, &mi.submenu, depth + 14.0, addr, path, st);
            }
        }
    }
    walk(u, &menu.submenus, 0.0, addr, &path, st);
}

fn label_edit(class: &str, st: &State, u: &mut Ui) {
    let t = u.t;
    u.pad = 20.0;
    u.y = 20.0;
    let bf = u.bold.clone().sized(15.0);
    let l = u.lay("Rename app label", &bf);
    let h = l.height;
    u.text_at(l, u.pad, u.y, t.fg);
    u.y += h + 8.0;
    u.label(class, t.cyan);
    u.y += 4.0;
    u.input(&st.input, class);
    u.small("Applies to every window of this class. Leave empty to reset.", t.muted);
    u.y += 6.0;
    u.buttons(&[("Cancel", PAction::Close, t.fg, None), ("Save", PAction::LabelSave, t.blue, None)]);
    u.y += 6.0;
}

fn confirm(c: Confirm, u: &mut Ui) {
    let t = u.t;
    let label = match c {
        Confirm::Logout => "Log Out",
        Confirm::Reboot => "Reboot",
        Confirm::Poweroff => "Shut Down",
    };
    u.pad = 20.0;
    u.y = 20.0;
    let bf = u.bold.clone().sized(18.0);
    let l = u.lay(&format!("{label}?"), &bf);
    let h = l.height;
    u.text_at(l.clone(), (u.w - l.width) / 2.0, u.y, t.fg);
    u.y += h + 12.0;
    let f = u.font.clone();
    let l = u.lay(&format!("Are you sure you want to {}?", label.to_lowercase()), &f);
    let h = l.height;
    u.text_at(l.clone(), (u.w - l.width) / 2.0, u.y, t.fg_muted);
    u.y += h + 16.0;
    u.buttons(&[("Cancel", PAction::Close, t.fg, None), (label, PAction::Confirmed(c), t.bg_dark, Some(t.yellow))]);
    u.y += 4.0;
}
