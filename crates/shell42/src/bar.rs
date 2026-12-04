//! M0 bar: current workspace, this output's workspaces, clock.

use crate::app::HyprView;
use config::{Color, Config, Position};
use ui::{Anchor, Canvas, Corners, Font, KeyboardMode, Layer, LayerSpec, OutputRef, Point, Rect, SurfaceId, TextEngine};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    FocusWorkspace(i64),
}

pub struct BarState {
    pub surface: SurfaceId,
    pub output: OutputRef,
    /// Clickable regions from the last paint, in paint order.
    pub hits: Vec<(Rect, Action)>,
    pub hovered: Option<usize>,
}

impl BarState {
    pub fn new(surface: SurfaceId, output: OutputRef) -> Self {
        Self { surface, output, hits: Vec::new(), hovered: None }
    }

    pub fn hit(&self, p: Point) -> Option<usize> {
        self.hits.iter().position(|(r, _)| r.contains(p))
    }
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
    }
}

const PAD_X: f32 = 12.0;
const EDGE: f32 = 8.0;
const HOVER: Color = Color::rgba(255, 255, 255, 26);

pub fn paint(bar: &mut BarState, cfg: &Config, view: &HyprView, text: &mut TextEngine, c: &mut Canvas) {
    bar.hits.clear();
    let t = &cfg.theme;
    let (w, h) = c.size();
    let ih = cfg.bar.item_height as f32;
    let y = ((h - ih) / 2.0).round();
    let font = Font::new(&cfg.general.font, cfg.general.font_size);
    let radius = Corners::all(t.radius);

    let monitor = view.monitors.iter().find(|m| m.name == bar.output.name);
    let active = monitor.map(|m| m.active_workspace.id);

    // Left: current workspace id, then this output's workspaces sorted by id.
    let mut x = EDGE;
    if let Some(id) = active {
        let l = text.layout(&id.to_string(), &font.clone().bold());
        let r = Rect::new(x, y, (l.width + 2.0 * PAD_X).max(ih), ih);
        c.fill_rrect(r, radius, t.bg);
        c.text(text, &l, r.x + (r.w - l.width) / 2.0, r.y + (ih - l.height) / 2.0, t.blue);
        x = r.right() + cfg.bar.spacing as f32;
    }

    let mut ws: Vec<_> = view
        .workspaces
        .iter()
        .filter(|w| w.id > 0 && w.monitor == bar.output.name)
        .collect();
    ws.sort_by_key(|w| w.id);
    for wsp in ws {
        let label = match wsp.lastwindowtitle.split([' ', '\u{2013}', '\u{2014}']).find(|s| !s.is_empty()) {
            Some(_) if wsp.windows > 0 => format!("{}  {}", wsp.id, leading_segment(&wsp.lastwindowtitle)),
            _ => format!("{}  empty", wsp.id),
        };
        let l = text.layout(&truncate(&label, 24), &font);
        let r = Rect::new(x, y, l.width + 2.0 * PAD_X, ih);
        if r.right() > w * 0.7 {
            break;
        }
        c.fill_rrect(r, radius, t.bg);
        if Some(wsp.id) == active {
            c.stroke_rrect(r, radius, 2.0, t.accent);
        }
        let i = bar.hits.len();
        if bar.hovered == Some(i) {
            c.fill_rrect(r, radius, HOVER);
        }
        c.text(text, &l, r.x + PAD_X, r.y + (ih - l.height) / 2.0, t.fg);
        bar.hits.push((r, Action::FocusWorkspace(wsp.id)));
        x = r.right() + cfg.bar.spacing as f32;
    }

    // Right: clock.
    let now = chrono::Local::now().format(&cfg.clock.format).to_string();
    let l = text.layout(&now, &font);
    let r = Rect::new(w - EDGE - l.width - 2.0 * PAD_X, y, l.width + 2.0 * PAD_X, ih);
    c.fill_rrect(r, radius, t.bg);
    c.text(text, &l, r.x + PAD_X, r.y + (ih - l.height) / 2.0, t.fg);
}

/// Title up to the first " – " / " — " (e.g. the IDEA project name).
fn leading_segment(title: &str) -> &str {
    title.split(" \u{2013} ").next().and_then(|s| s.split(" \u{2014} ").next()).unwrap_or(title).trim()
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('\u{2026}');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments() {
        assert_eq!(leading_segment("smartfacts – file.yaml"), "smartfacts");
        assert_eq!(leading_segment("a — b"), "a");
        assert_eq!(leading_segment("plain"), "plain");
        assert_eq!(truncate("abcdef", 4), "abc\u{2026}");
        assert_eq!(truncate("abc", 4), "abc");
    }
}
