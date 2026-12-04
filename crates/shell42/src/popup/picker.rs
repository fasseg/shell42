//! Search-and-pick dialogs: app launcher, clipboard history, password store.
//! Fixed height (rows are padded) so the centred dialog doesn't jump while typing.

use super::ui::{Op, Ui};
use super::{PAction, State};
use crate::bar::Model;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use std::cell::RefCell;
use std::path::PathBuf;
use ui::{Corners, Rect};

/// Rows shown by the clipboard and pass pickers.
pub const LIST_ROWS: usize = 12;
const APP_ROW: f32 = 48.0;
const ROW: f32 = 34.0;
const MAX_RECENT: usize = 20;

thread_local! {
    static MATCHER: RefCell<Matcher> = RefCell::new(Matcher::new(Config::DEFAULT));
}

/// Fuzzy-ranks `items` by their haystack; ties keep input order. Empty query keeps all.
pub fn rank<T>(query: &str, items: impl Iterator<Item = (T, String)>, limit: usize) -> Vec<T> {
    rank2(query, items.map(|(t, h)| (t, h, String::new())), limit)
}

/// Like `rank`, with a secondary haystack that counts half as much as the primary one.
pub fn rank2<T>(query: &str, items: impl Iterator<Item = (T, String, String)>, limit: usize) -> Vec<T> {
    let q = query.trim();
    if q.is_empty() {
        return items.take(limit).map(|(t, ..)| t).collect();
    }
    let pat = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
    MATCHER.with_borrow_mut(|m| {
        let mut buf = Vec::new();
        let mut v: Vec<(u32, usize, T)> = items
            .enumerate()
            .filter_map(|(i, (t, h, h2))| {
                let a = pat.score(Utf32Str::new(&h, &mut buf), m).map(|s| s * 2);
                let b = if h2.is_empty() { None } else { pat.score(Utf32Str::new(&h2, &mut buf), m) };
                a.max(b).map(|s| (s, i, t))
            })
            .collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        v.into_iter().take(limit).map(|x| x.2).collect()
    })
}

fn recent_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"));
    base.join("shell42/recent-apps")
}

pub fn load_recent() -> Vec<String> {
    std::fs::read_to_string(recent_path()).map(|s| s.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect()).unwrap_or_default()
}

/// Moves `id` to the front and persists the list.
pub fn push_recent(recent: &mut Vec<String>, id: &str) {
    recent.retain(|r| r != id);
    recent.insert(0, id.to_owned());
    recent.truncate(MAX_RECENT);
    let p = recent_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&p, recent.join("\n") + "\n") {
        log::warn!("recent apps: {e}");
    }
}

/// A launcher result: an app, or one of its desktop actions.
pub enum Hit<'a> {
    App(&'a services::apps::App),
    Action(&'a services::apps::App, usize),
}

pub fn launcher_results<'a>(m: &Model<'a>, query: &str) -> Vec<Hit<'a>> {
    let apps = m.apps;
    let find = |id: &str| apps.iter().find(|a| a.id == id);
    // Order breaks score ties: favourites, recents, then alphabetical.
    let mut order: Vec<&services::apps::App> = Vec::with_capacity(apps.len());
    for id in m.cfg.launcher.favorites.iter().chain(m.recent.iter()) {
        if let Some(a) = find(id)
            && !order.iter().any(|o| o.id == a.id)
        {
            order.push(a);
        }
    }
    for a in apps {
        if !order.iter().any(|o| o.id == a.id) {
            order.push(a);
        }
    }
    let mut cands: Vec<(Hit, String, String)> = order
        .iter()
        .map(|a| {
            let mut h = String::new();
            for s in a.generic_name.iter().chain(&a.keywords) {
                h.push_str(s);
                h.push(' ');
            }
            if let Some(bin) = a.exec.split_whitespace().next().and_then(|b| b.rsplit('/').next()) {
                h.push_str(bin);
            }
            (Hit::App(a), a.name.clone(), h)
        })
        .collect();
    if m.cfg.launcher.show_actions && !query.trim().is_empty() {
        for a in &order {
            for (i, act) in a.actions.iter().enumerate() {
                cands.push((Hit::Action(a, i), format!("{} {}", a.name, act.name), String::new()));
            }
        }
    }
    rank2(query, cands.into_iter(), m.cfg.launcher.max_results.max(1))
}

fn title(u: &mut Ui, s: &str) {
    let t = u.t;
    let f = u.bold.clone().sized(15.0);
    let l = u.lay(s, &f);
    let h = l.height;
    u.text_at(l, u.pad, u.y, t.fg);
    u.y += h + 10.0;
}

/// One selectable row; returns its rect.
fn row(u: &mut Ui, h: f32, action: PAction, right: Option<PAction>) -> Rect {
    let r = Rect::new(u.pad - 6.0, u.y, u.inner() + 12.0, h);
    if u.hit(r, action, right, true) {
        u.rect(r, Corners::all(6.0), super::ui::HOVER);
    }
    u.y += h + 2.0;
    r
}

fn clipped(u: &mut Ui, s: &str, font: &ui::Font, x: f32, y_mid: f32, w: f32, col: config::Color) {
    let l = u.lay(s, font);
    let clip = Rect::new(x, y_mid - l.height, w.max(0.0), l.height * 2.0);
    u.ops.push(Op::Text(l.clone(), x, y_mid - l.height / 2.0, col, clip));
}

pub fn launcher(m: &Model, st: &State, u: &mut Ui) {
    let t = u.t;
    u.pad = 16.0;
    u.y = 16.0;
    u.input(&st.input, "Search applications…");
    let hits = launcher_results(m, &st.input);
    let px = 64;
    let rows = m.cfg.launcher.max_results.max(1);
    let end = u.y + rows as f32 * (APP_ROW + 2.0);
    if hits.is_empty() {
        u.label(if m.apps.is_empty() { "Loading…" } else { "No matches" }, t.muted);
    }
    for h in &hits {
        let (app, action_idx) = match h {
            Hit::App(a) => (*a, None),
            Hit::Action(a, i) => (*a, Some(*i)),
        };
        let action = match action_idx {
            Some(i) => PAction::LaunchAction { id: app.id.clone(), idx: i },
            None => PAction::Launch(app.id.clone()),
        };
        let r = row(u, APP_ROW, action, None);
        let ix = r.x + 8.0;
        if let Some(pm) = app.icon.as_deref().and_then(|n| crate::bar::named_icon(m, n, px)) {
            u.image(pm, Rect::new(ix, r.y + (APP_ROW - 32.0) / 2.0, 32.0, 32.0));
        } else {
            let f = u.icon.clone();
            let l = u.lay("\u{f08c6}", &f);
            u.text_at(l.clone(), ix + (32.0 - l.width) / 2.0, r.y + (APP_ROW - l.height) / 2.0, t.muted);
        }
        let x = ix + 44.0;
        let w = r.right() - 8.0 - x;
        let name = match action_idx {
            Some(i) => format!("{} — {}", app.name, app.actions[i].name),
            None => app.name.clone(),
        };
        let sub = app.comment.as_deref().or(app.generic_name.as_deref()).unwrap_or_default();
        let (f, sf) = (u.font.clone(), u.small.clone());
        if sub.is_empty() {
            clipped(u, &name, &f, x, r.y + APP_ROW / 2.0, w, t.fg);
        } else {
            clipped(u, &name, &f, x, r.y + APP_ROW * 0.34, w, t.fg);
            clipped(u, sub, &sf, x, r.y + APP_ROW * 0.72, w, t.fg_muted);
        }
    }
    u.y = end.max(u.y) + 8.0;
}

pub fn clipboard(m: &Model, st: &State, u: &mut Ui) {
    let t = u.t;
    u.pad = 16.0;
    u.y = 16.0;
    title(u, "Clipboard");
    u.input(&st.input, "Filter…");
    let hits = rank(&st.input, m.clip.iter().map(|e| (e, e.preview.clone())), LIST_ROWS);
    let end = u.y + LIST_ROWS as f32 * (ROW + 2.0);
    if hits.is_empty() {
        u.label(if m.clip.is_empty() { "History is empty" } else { "No matches" }, t.muted);
    }
    for e in hits {
        let r = row(u, ROW, PAction::ClipCopy(e.line.clone()), Some(PAction::ClipDelete(e.line.clone())));
        let (g, col) = if e.binary { ("\u{f02e9}", t.cyan) } else { ("\u{f014c}", t.muted) };
        let f = u.icon.clone();
        let l = u.lay(g, &f);
        u.text_at(l.clone(), r.x + 8.0, r.y + (ROW - l.height) / 2.0, col);
        let ff = u.font.clone();
        clipped(u, &e.preview, &ff, r.x + 36.0, r.y + ROW / 2.0, r.w - 44.0, t.fg);
    }
    u.y = end.max(u.y) + 4.0;
    u.small("Enter copies · right-click deletes", t.muted);
    u.y += 8.0;
}

pub fn pass(m: &Model, st: &State, u: &mut Ui) {
    let t = u.t;
    u.pad = 16.0;
    u.y = 16.0;
    title(u, "Passwords");
    u.input(&st.input, "Search entries…");
    let hits = rank(&st.input, m.pass.iter().map(|e| (e, e.clone())), LIST_ROWS);
    let end = u.y + LIST_ROWS as f32 * (ROW + 2.0);
    if hits.is_empty() {
        u.label(if m.pass.is_empty() { "Store is empty" } else { "No matches" }, t.muted);
    }
    for e in hits {
        let r = row(u, ROW, PAction::PassType(e.clone()), Some(PAction::PassCopy(e.clone())));
        let f = u.icon.clone();
        let l = u.lay("\u{f0306}", &f);
        u.text_at(l.clone(), r.x + 8.0, r.y + (ROW - l.height) / 2.0, t.yellow);
        let (dir, leaf) = e.rsplit_once('/').map_or(("", e.as_str()), |(d, l)| (d, l));
        let ff = u.font.clone();
        let x = r.x + 36.0;
        let ll = u.lay(leaf, &ff);
        let lw = ll.width;
        clipped(u, leaf, &ff, x, r.y + ROW / 2.0, r.w - 44.0, t.fg);
        if !dir.is_empty() {
            let sf = u.small.clone();
            clipped(u, dir, &sf, x + lw + 10.0, r.y + ROW / 2.0, r.right() - 8.0 - (x + lw + 10.0), t.fg_muted);
        }
    }
    u.y = end.max(u.y) + 4.0;
    u.small("Enter types the password · right-click copies it", t.muted);
    u.y += 8.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_orders_by_score_then_input() {
        let items = ["Firefox", "Files", "Thunar File Manager", "fish"];
        let r = rank("fi", items.iter().map(|s| (*s, s.to_string())), 10);
        assert!(r.contains(&"Firefox") && r.contains(&"Files"));
        assert_eq!(rank("", items.iter().map(|s| (*s, s.to_string())), 2), vec!["Firefox", "Files"]);
        assert!(rank("zzz", items.iter().map(|s| (*s, s.to_string())), 10).is_empty());
    }
}
