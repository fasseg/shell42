//! Alt+Tab workspace switcher: cover-flow of the focused output's occupied workspaces.
//! The overlay grabs the keyboard and confirms when Alt is released, so only the
//! `ALT + Tab` bind is needed.

use crate::overview::{WsPaint, logical, paint_ws};
use hypr::Monitor;
use std::time::{Duration, Instant};
use ui::{Anchor, Canvas, Color, Corners, Font, KeyboardMode, Layer, LayerSpec, Rect, SurfaceId, TextEngine, Transform};

pub struct Switcher {
    pub surface: SurfaceId,
    pub output: String,
    /// Workspace ids in display order.
    pub items: Vec<i64>,
    pub sel: usize,
    /// Animated position: from `from` towards `sel` since `moved`.
    pub from: f32,
    pub moved: Instant,
    pub serial: u64,
    /// Opened by the Alt+Tab bind: releasing Alt (or the timeout) switches. Otherwise
    /// (`msg switcher`) Enter switches and the timeout cancels.
    pub hold: bool,
}

/// Card size for an output.
pub fn card(cfg: &config::Switcher, mon: &Monitor) -> (f32, f32) {
    let (w, h) = logical(mon);
    let cw = (w * 0.378).clamp(cfg.card_min as f32, cfg.card_max as f32);
    (cw, cw * h / w)
}

pub fn spec(ch: f32) -> LayerSpec {
    LayerSpec {
        namespace: "shell42-switcher".into(),
        layer: Layer::Overlay,
        // Full width, vertically centred: only the card strip is buffered.
        anchor: Anchor::LEFT | Anchor::RIGHT,
        size: (0, (ch * 1.25 + 70.0).round() as u32),
        exclusive_zone: -1,
        margin: (0, 0, 0, 0),
        keyboard: KeyboardMode::Exclusive,
        solid: false,
    }
}

/// Occupied workspaces of `mon`, MRU or by id; the current one first in MRU order.
pub fn items(view: &crate::app::HyprView, mon: &Monitor, mru: &[i64], use_mru: bool) -> Vec<i64> {
    let mut ids: Vec<i64> = view
        .workspaces
        .iter()
        .filter(|w| w.id > 0 && w.monitor == mon.name && view.clients.iter().any(|c| c.workspace.id == w.id && c.mapped))
        .map(|w| w.id)
        .collect();
    ids.sort_unstable();
    if use_mru {
        let rank = |id: &i64| mru.iter().position(|m| m == id).unwrap_or(usize::MAX);
        ids.sort_by_key(|id| (rank(id), *id));
    }
    ids
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

impl Switcher {
    /// Current animated position.
    pub fn pos(&self, dur: Duration) -> f32 {
        let t = if dur.is_zero() { 1.0 } else { (self.moved.elapsed().as_secs_f32() / dur.as_secs_f32()).min(1.0) };
        self.from + (self.sel as f32 - self.from) * ease_out(t)
    }

    pub fn step(&mut self, d: i32, dur: Duration) {
        let n = self.items.len() as i32;
        if n == 0 {
            return;
        }
        self.from = self.pos(dur);
        let next = (self.sel as i32 + d).rem_euclid(n) as usize;
        // Wrapping jumps straight to the far end instead of sliding across everything.
        if (next as i32 - self.sel as i32).abs() > 1 {
            self.from = next as f32 - d.signum() as f32;
        }
        self.sel = next;
        self.moved = Instant::now();
    }
}

pub fn paint(s: &Switcher, c: &mut Canvas, text: &mut TextEngine, p: &WsPaint, mon: &Monitor, cfg: &config::Config) {
    let sc = &cfg.switcher;
    let th = &cfg.theme;
    let (w, h) = c.size();
    c.clear(Color::rgba(0, 0, 0, 0));
    let (cw, ch) = card(sc, mon);
    let pos = s.pos(Duration::from_millis(sc.anim_ms));
    let cy = (ch * 1.25) / 2.0 + 10.0;
    let mut order: Vec<(usize, f32)> = s.items.iter().enumerate().map(|(i, _)| (i, i as f32 - pos)).filter(|(_, d)| d.abs() <= 3.5).collect();
    // Far cards first so the centre one ends up on top.
    order.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
    for (i, d) in order {
        let a = d.abs();
        let near = a.min(1.0);
        let offset = d.signum() * (near * cw * 0.72 + (a - 1.0).max(0.0) * cw * 0.28);
        let scale = 1.0 - near * (1.0 - sc.side_scale);
        let angle = (d.clamp(-1.0, 1.0) * sc.angle).to_radians();
        let opacity = if a < 0.01 { 1.0 } else { (1.0 - a * 0.1).max(0.5) };
        // Fake Y rotation: squash horizontally, shear vertically (far edge recedes).
        let (sx, sy) = (scale * angle.cos(), scale);
        let ky = -angle.sin() * 0.18 * scale;
        let cx = w / 2.0 + offset;
        let t = Transform::from_row(sx, ky, 0.0, sy, cx - sx * cw / 2.0 - 0.0, cy - sy * ch / 2.0 - ky * cw / 2.0);
        let r = Rect::new(0.0, 0.0, cw, ch);
        c.fill_rrect_transformed(r, Corners::all(th.radius), th.muted.with_alpha(0.95 * opacity), t);
        paint_ws(c, p, s.items[i], mon, r.inset(3.0, 3.0), (th.radius - 3.0).max(0.0), opacity, t);
        if a < 0.5 {
            c.stroke_rrect_transformed(r, Corners::all(th.radius), 3.0, th.cyan, t);
        }
    }
    // Title of the selected workspace under the strip.
    if let Some(&ws) = s.items.get(s.sel) {
        let win = p.view.clients.iter().filter(|c| c.workspace.id == ws && c.mapped).min_by_key(|c| c.focus_history_id);
        let title = win.map_or(String::new(), |c| if c.title.is_empty() { c.class.clone() } else { c.title.clone() });
        let label = format!("{ws}  ·  {title}");
        let f = Font::new(&cfg.general.font, cfg.general.font_size + 2.0);
        let l = text.layout(&label, &f);
        let lw = l.width.min(w * 0.6);
        let br = Rect::new((w - lw) / 2.0 - 16.0, h - l.height - 22.0, lw + 32.0, l.height + 14.0);
        c.fill_rrect(br, Corners::all(br.h / 2.0), th.bg_dark.with_alpha(0.9));
        c.text_clipped(text, &l, br.x + 16.0, br.y + 7.0, th.fg, br.inset(16.0, 0.0));
    }
}
