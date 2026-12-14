//! Workspace overview (one full-screen layer per output: a grid of that output's workspaces
//! with their windows drawn at scale) and the shared workspace painter the switcher reuses.

use crate::app::HyprView;
use hypr::{Client, Monitor};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use ui::{Anchor, Canvas, Color, Corners, Font, KeyboardMode, Layer, LayerSpec, Pixmap, Point, Rect, SurfaceId, TextEngine, Transform};

/// Window thumbnails by address.
pub type Thumbs = HashMap<String, Rc<Pixmap>>;

/// Longest side of a cached thumbnail, physical pixels.
pub const THUMB_MAX: u32 = 640;

/// Wallpaper path: explicit, or `path = …` from hyprpaper.conf for `auto`.
pub fn wallpaper_path(setting: &str) -> Option<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    let expand = |p: &str| {
        let p = p.trim();
        let p = p.strip_prefix("$HOME").or_else(|| p.strip_prefix('~')).map_or_else(|| p.to_owned(), |rest| format!("{home}{rest}"));
        PathBuf::from(p)
    };
    match setting.trim() {
        "" => None,
        "auto" => {
            let conf = std::fs::read_to_string(format!("{home}/.config/hypr/hyprpaper.conf")).ok()?;
            conf.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == "path").then(|| expand(v))
            })
        }
        p => Some(expand(p)),
    }
}

/// Loads the wallpaper downscaled for tile use.
pub fn load_wallpaper(setting: &str) -> Option<Rc<Pixmap>> {
    let p = wallpaper_path(setting)?;
    let full = ui::image::load(&p)?;
    ui::image::downscale(&full, 1280, 1280).map(Rc::new)
}

/// Windows to show for workspace `ws`, bottom to top (tiled first, then floating; focus order).
pub fn windows_of(view: &HyprView, ws: i64) -> Vec<&Client> {
    let mut v: Vec<&Client> = view.clients.iter().filter(|c| c.workspace.id == ws && c.mapped && !c.hidden).collect();
    v.sort_by_key(|c| (c.floating, std::cmp::Reverse(c.focus_history_id)));
    v
}

/// Logical size of a monitor.
pub fn logical(m: &Monitor) -> (f32, f32) {
    let s = m.scale.max(0.1) as f32;
    let (w, h) = (m.width as f32 / s, m.height as f32 / s);
    if m.transform % 2 == 1 { (h, w) } else { (w, h) }
}

/// A window's rect inside a tile `r` showing monitor `mon`.
pub fn window_rect(c: &Client, mon: &Monitor, r: Rect) -> Rect {
    let (mw, mh) = logical(mon);
    let (sx, sy) = (r.w / mw, r.h / mh);
    Rect::new(r.x + (c.at[0] - mon.x) as f32 * sx, r.y + (c.at[1] - mon.y) as f32 * sy, c.size[0] as f32 * sx, c.size[1] as f32 * sy)
}

pub struct WsPaint<'a> {
    pub view: &'a HyprView,
    pub thumbs: &'a Thumbs,
    pub wallpaper: Option<&'a Rc<Pixmap>>,
    pub theme: &'a config::Theme,
}

/// Paints workspace `ws` of `mon` into `r` (local coords), transformed by `t`.
#[allow(clippy::too_many_arguments)]
pub fn paint_ws(c: &mut Canvas, p: &WsPaint, ws: i64, mon: &Monitor, r: Rect, radius: f32, opacity: f32, t: Transform) {
    let th = p.theme;
    match p.wallpaper {
        Some(wp) => c.pixmap_transformed(wp, r, radius, opacity, t),
        None => c.fill_rrect_transformed(r, Corners::all(radius), th.bg_dark.with_alpha(opacity), t),
    }
    for w in windows_of(p.view, ws) {
        let wr = window_rect(w, mon, r);
        if wr.w < 2.0 || wr.h < 2.0 {
            continue;
        }
        match p.thumbs.get(&w.address) {
            Some(pm) => c.pixmap_transformed(pm, wr, 4.0, opacity, t),
            None => {
                c.fill_rrect_transformed(wr, Corners::all(4.0), th.bg_highlight.with_alpha(opacity * 0.95), t);
                c.stroke_rrect_transformed(wr, Corners::all(4.0), 1.0, th.muted.with_alpha(opacity), t);
            }
        }
    }
}

// ------------------------------------------------------------------ overview

pub struct Overview {
    /// (surface, output name) per output.
    pub surfaces: Vec<(SurfaceId, String)>,
    pub pointer: Option<(SurfaceId, Point)>,
}

pub fn spec(keyboard: bool) -> LayerSpec {
    LayerSpec {
        namespace: "shell42-overview".into(),
        layer: Layer::Overlay,
        anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        size: (0, 0),
        exclusive_zone: -1,
        margin: (0, 0, 0, 0),
        keyboard: if keyboard { KeyboardMode::Exclusive } else { KeyboardMode::None },
        solid: false,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Hit {
    Window(String),
    Workspace(i64),
    Close,
}

pub struct Tile {
    pub ws: i64,
    pub rect: Rect,
}

/// Grid of `mon`'s workspaces on a `w`×`h` surface, filling `overview.size` of the space
/// beside the bar (the surface covers the bar too).
pub fn layout(view: &HyprView, mon: &Monitor, full: &config::Config, w: f32, h: f32) -> Vec<Tile> {
    let cfg = &full.overview;
    let mut ids: Vec<i64> = view.workspaces.iter().filter(|ws| ws.id > 0 && ws.monitor == mon.name).map(|ws| ws.id).collect();
    ids.sort_unstable();
    if ids.is_empty() {
        return Vec::new();
    }
    let n = ids.len();
    let cols = n.min(cfg.columns.max(1));
    let rows = n.div_ceil(cols);
    let gap = cfg.gap as f32;
    let (mw, mh) = logical(mon);
    let aspect = mh / mw;
    let bar = if full.bar.on_output(&mon.name) { (full.bar.height() as f32).min(h / 2.0) } else { 0.0 };
    let (top, avail_h) = (if full.bar.position == config::Position::Top { bar } else { 0.0 }, h - bar);
    let size = cfg.size.clamp(0.1, 1.0);
    let (bw, bh) = (w * size, avail_h * size);
    let tw = ((bw - (cols - 1) as f32 * gap) / cols as f32).min(((bh - (rows - 1) as f32 * gap) / rows as f32) / aspect).max(1.0);
    let th = tw * aspect;
    let gh = rows as f32 * th + (rows - 1) as f32 * gap;
    let y0 = top + (avail_h - gh) / 2.0;
    ids.iter()
        .enumerate()
        .map(|(i, &ws)| {
            let (row, col) = (i / cols, i % cols);
            // Last row centred when it is short.
            let in_row = if row == rows - 1 { n - row * cols } else { cols };
            let rw = in_row as f32 * tw + (in_row - 1) as f32 * gap;
            let x0 = (w - rw) / 2.0;
            Tile { ws, rect: Rect::new(x0 + col as f32 * (tw + gap), y0 + row as f32 * (th + gap), tw, th) }
        })
        .collect()
}

pub fn hit(view: &HyprView, mon: &Monitor, tiles: &[Tile], p: Point) -> Hit {
    for t in tiles {
        if !t.rect.contains(p) {
            continue;
        }
        let top = windows_of(view, t.ws).into_iter().rev().find(|c| window_rect(c, mon, t.rect).contains(p));
        return match top {
            Some(c) => Hit::Window(c.address.clone()),
            None => Hit::Workspace(t.ws),
        };
    }
    Hit::Close
}

#[allow(clippy::too_many_arguments)]
pub fn paint(c: &mut Canvas, text: &mut TextEngine, p: &WsPaint, mon: &Monitor, cfg: &config::Config, pointer: Option<Point>, focused_ws: Option<i64>) {
    let th = &cfg.theme;
    let (w, h) = c.size();
    c.clear(Color::rgba(0, 0, 0, 0));
    c.fill_rect(Rect::new(0.0, 0.0, w, h), th.bg_dark.with_alpha(0.85));
    let tiles = layout(p.view, mon, cfg, w, h);
    let hover = pointer.map(|pt| hit(p.view, mon, &tiles, pt));
    let r = th.radius;
    for t in &tiles {
        let active = mon.active_workspace.id == t.ws;
        let focused = focused_ws == Some(t.ws);
        let hovered = matches!(&hover, Some(Hit::Workspace(id)) if *id == t.ws) || matches!(&hover, Some(Hit::Window(_))) && pointer.is_some_and(|pt| t.rect.contains(pt));
        let (bw, bc) = if focused {
            (3.0, th.cyan)
        } else if active || hovered {
            (2.0, th.accent)
        } else {
            (1.0, th.muted)
        };
        c.fill_rrect(t.rect, Corners::all(r), th.bg);
        let inner = t.rect.inset(bw, bw);
        paint_ws(c, p, t.ws, mon, inner, (r - bw).max(0.0), 1.0, Transform::identity());
        c.stroke_rrect(t.rect, Corners::all(r), bw, bc);
        // Workspace number badge.
        let f = Font::new(&cfg.general.font, cfg.general.font_size).bold();
        let l = text.layout(&t.ws.to_string(), &f);
        let br = Rect::new(t.rect.x + 8.0, t.rect.y + 8.0, l.width + 14.0, l.height + 6.0);
        c.fill_rrect(br, Corners::all(6.0), th.bg_dark.with_alpha(0.85));
        c.text(text, &l, br.x + 7.0, br.y + 3.0, if focused { th.cyan } else { th.fg });
        // Titles centred on windows big enough to carry one.
        for win in windows_of(p.view, t.ws) {
            let wr = window_rect(win, mon, inner);
            if wr.h < 48.0 || wr.w < 60.0 {
                continue;
            }
            let label = if win.title.is_empty() { win.class.as_str() } else { win.title.as_str() };
            let size = (wr.h * 0.14).clamp(14.0, 26.0);
            let f = Font::new(&cfg.general.font, size);
            let max_w = (wr.w - 28.0).max(20.0);
            let l = text.layout_wrapped(label, &f, max_w, 2);
            let bx = Rect::new(wr.x + (wr.w - l.width - 20.0) / 2.0, wr.y + (wr.h - l.height - 12.0) / 2.0, l.width + 20.0, l.height + 12.0);
            c.fill_rrect(bx, Corners::all(8.0), th.bg_dark.with_alpha(0.88));
            let hov = matches!(&hover, Some(Hit::Window(a)) if *a == win.address);
            c.text_clipped(text, &l, bx.x + 10.0, bx.y + 6.0, if hov { th.cyan } else { th.fg }, bx);
        }
    }
}
