//! Hover tooltips for bar pills (shown after a delay, never while a popup is open).

use crate::bar::{Model, Tip};
use std::rc::Rc;
use ui::{Anchor, Canvas, Corners, Font, KeyboardMode, Layer, LayerSpec, Rect, SurfaceId, TextEngine, TextLayout};

pub const DELAY_MS: u64 = 500;
const PAD: (f32, f32) = (16.0, 10.0);

pub struct Tooltip {
    pub bar: SurfaceId,
    pub anchor: Rect,
    pub tip: Tip,
    pub serial: u64,
    pub surface: Option<SurfaceId>,
}

pub fn text(tip: Tip, m: &Model) -> String {
    match tip {
        Tip::Volume => {
            let name = |n: Option<&services::audio::Node>| n.map_or("None".to_owned(), |n| n.description.clone());
            format!("Out: {}\n In: {}", name(m.audio.sink()), name(m.audio.source()))
        }
        Tip::Clock => chrono::Local::now().format(&m.cfg.clock.tooltip_format).to_string(),
    }
}

fn font(m: &config::Config, tip: Tip) -> Font {
    match tip {
        Tip::Clock => Font::new(&m.general.font, m.general.font_size + 2.0),
        Tip::Volume => Font::new(&m.general.font, m.general.font_size - 4.0),
    }
}

fn layouts(s: &str, f: &Font, text: &mut TextEngine) -> Vec<Rc<TextLayout>> {
    s.lines().map(|l| text.layout(l, f)).collect()
}

/// Logical size for the tooltip's current text.
pub fn size(tip: Tip, m: &Model, text: &mut TextEngine) -> (f32, f32) {
    let ls = layouts(&self::text(tip, m), &font(m.cfg, tip), text);
    let w = ls.iter().map(|l| l.width).fold(0.0, f32::max);
    let h: f32 = ls.iter().map(|l| l.height).sum();
    let pad = if tip == Tip::Clock { (32.0, 24.0) } else { PAD };
    ((w + 2.0 * pad.0).ceil(), (h + 2.0 * pad.1).ceil())
}

pub fn spec(cfg: &config::Config, x: f32, w: f32, h: f32) -> LayerSpec {
    let (edge, margin) = match cfg.bar.position {
        config::Position::Top => (Anchor::TOP, (5, 0, 0, x.round() as i32)),
        config::Position::Bottom => (Anchor::BOTTOM, (0, 0, 5, x.round() as i32)),
    };
    LayerSpec {
        namespace: "shell42-tooltip".into(),
        layer: Layer::Overlay,
        anchor: edge | Anchor::LEFT,
        size: (w as u32, h as u32),
        exclusive_zone: 0,
        margin,
        keyboard: KeyboardMode::None,
        solid: false,
    }
}

pub fn paint(tip: Tip, m: &Model, text: &mut TextEngine, c: &mut Canvas) {
    let t = &m.cfg.theme;
    let (w, h) = c.size();
    let r = Rect::new(0.0, 0.0, w, h);
    match tip {
        Tip::Clock => c.fill_rrect(r, Corners::all(t.radius), t.bg_highlight),
        Tip::Volume => {
            c.fill_rrect(r, Corners::all(4.0), t.bg);
            c.stroke_rrect(r, Corners::all(4.0), 1.0, t.muted);
        }
    }
    let ls = layouts(&self::text(tip, m), &font(m.cfg, tip), text);
    let total: f32 = ls.iter().map(|l| l.height).sum();
    let mut y = (h - total) / 2.0;
    for l in ls {
        let x = if tip == Tip::Clock { (w - l.width) / 2.0 } else { PAD.0 };
        c.text(text, &l, x, y, t.fg);
        y += l.height;
    }
}
