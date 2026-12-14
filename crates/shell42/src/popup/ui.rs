//! Immediate-mode widgets for popups: a builder records draw ops and hit regions,
//! the popup surface replays the ops (with slide/scroll offsets) on paint.

use super::PAction;
use config::Theme;
use std::rc::Rc;
use ui::{Canvas, Color, Corners, Font, Pixmap, Point, Rect, TextEngine, TextLayout};

pub const HOVER: Color = Color::rgba(255, 255, 255, 26);
pub const ROW_H: f32 = 32.0;

pub enum Op {
    Rect(Rect, Corners, Color),
    Stroke(Rect, Corners, f32, Color),
    Text(Rc<TextLayout>, f32, f32, Color, Rect),
    Image(Rc<Pixmap>, Rect),
    Graph(Rect, Vec<f32>, Color),
    Bars(Rect, Vec<f32>, Color),
}

pub fn paint_ops(ops: &[Op], c: &mut Canvas, text: &mut TextEngine) {
    for op in ops {
        match op {
            Op::Rect(r, k, col) => c.fill_rrect(*r, *k, *col),
            Op::Stroke(r, k, w, col) => c.stroke_rrect(*r, *k, *w, *col),
            Op::Text(l, x, y, col, clip) => c.text_clipped(text, l, *x, *y, *col, *clip),
            Op::Image(pm, r) => c.pixmap(pm, *r),
            Op::Graph(r, v, col) => c.fill_graph(*r, v, *col),
            Op::Bars(r, v, col) => c.fill_bars(*r, v, *col),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub rect: Rect,
    pub action: PAction,
    pub right: Option<PAction>,
    /// Reachable with Tab/arrows; Enter activates.
    pub focusable: bool,
    /// Click position along the rect is passed as a 0..1 fraction (sliders).
    pub slider: bool,
}

pub struct Ui<'a> {
    pub text: &'a mut TextEngine,
    pub t: &'a Theme,
    pub font: Font,
    pub small: Font,
    pub bold: Font,
    pub icon: Font,
    pub w: f32,
    pub pad: f32,
    pub y: f32,
    pub ops: Vec<Op>,
    pub hits: Vec<Hit>,
    /// Pointer in content coordinates.
    pub pointer: Option<Point>,
    /// Keyboard-selected focusable index.
    pub sel: Option<usize>,
    focusables: usize,
}

impl<'a> Ui<'a> {
    pub fn new(text: &'a mut TextEngine, cfg: &'a config::Config, w: f32, pointer: Option<Point>, sel: Option<usize>) -> Self {
        let g = &cfg.general;
        Self {
            text,
            t: &cfg.theme,
            font: Font::new(&g.font, g.font_size - 2.0),
            small: Font::new(&g.font, g.font_size - 4.0),
            bold: Font::new(&g.font, g.font_size - 1.0).bold(),
            icon: Font::new(&g.icon_font, g.font_size),
            w,
            pad: 14.0,
            y: 14.0,
            ops: Vec::new(),
            hits: Vec::new(),
            pointer,
            sel,
            focusables: 0,
        }
    }

    pub fn inner(&self) -> f32 {
        self.w - 2.0 * self.pad
    }

    pub fn lay(&mut self, s: &str, f: &Font) -> Rc<TextLayout> {
        self.text.layout(s, f)
    }


    /// Content height so far, with bottom padding.
    pub fn height(&self) -> f32 {
        self.y + self.pad
    }

    fn clip(&self) -> Rect {
        Rect::new(self.pad, -10_000.0, self.inner(), 20_000.0)
    }

    pub fn text_at(&mut self, l: Rc<TextLayout>, x: f32, y: f32, col: Color) {
        let clip = self.clip();
        self.ops.push(Op::Text(l, x, y, col, clip));
    }

    fn line(&mut self, s: &str, f: Font, col: Color) {
        let l = self.lay(s, &f);
        let h = l.height;
        self.text_at(l, self.pad, self.y, col);
        self.y += h + 4.0;
    }


    pub fn label(&mut self, s: &str, col: Color) {
        let f = self.font.clone();
        self.line(s, f, col);
    }

    pub fn small(&mut self, s: &str, col: Color) {
        let f = self.small.clone();
        self.line(s, f, col);
    }

    /// Key on the left (muted), value right-aligned.
    pub fn kv(&mut self, k: &str, v: &str, vcol: Color) {
        let f = self.font.clone();
        let kl = self.lay(k, &f);
        let vl = self.lay(v, &f);
        let h = kl.height.max(vl.height);
        let vx = self.w - self.pad - vl.width;
        self.text_at(kl, self.pad, self.y, self.t.fg_muted);
        self.text_at(vl, vx, self.y, vcol);
        self.y += h + 4.0;
    }

    pub fn sep(&mut self) {
        self.y += 4.0;
        self.ops.push(Op::Rect(Rect::new(self.pad, self.y, self.inner(), 1.0), Corners::default(), self.t.muted));
        self.y += 6.0;
    }

    fn hovered(&self, r: Rect, focus_idx: Option<usize>) -> bool {
        self.pointer.is_some_and(|p| r.contains(p)) || (focus_idx.is_some() && focus_idx == self.sel)
    }

    /// Registers a hit; returns whether it is hovered/selected.
    pub fn hit(&mut self, rect: Rect, action: PAction, right: Option<PAction>, focusable: bool) -> bool {
        let idx = focusable.then(|| {
            self.focusables += 1;
            self.focusables - 1
        });
        let hov = self.hovered(rect, idx);
        self.hits.push(Hit { rect, action, right, focusable, slider: false });
        hov
    }

    /// A full-width clickable row: optional icon, label, optional right text.
    pub fn row(&mut self, icon: Option<(&str, Color)>, label: &str, right: Option<(&str, Color)>, action: PAction, active: bool) -> Rect {
        self.row_ex(icon, label, right, action, None, active, self.t.fg)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn row_ex(
        &mut self,
        icon: Option<(&str, Color)>,
        label: &str,
        right: Option<(&str, Color)>,
        action: PAction,
        right_click: Option<PAction>,
        active: bool,
        col: Color,
    ) -> Rect {
        let r = Rect::new(self.pad - 6.0, self.y, self.inner() + 12.0, ROW_H);
        let hov = self.hit(r, action, right_click, true);
        if active {
            self.ops.push(Op::Rect(r, Corners::all(6.0), self.t.bg_highlight));
        }
        if hov {
            self.ops.push(Op::Rect(r, Corners::all(6.0), HOVER));
        }
        let mut x = self.pad;
        if let Some((g, c)) = icon {
            let f = self.icon.clone();
            let l = self.lay(g, &f);
            let ly = r.y + (ROW_H - l.height) / 2.0;
            self.text_at(l, x, ly, c);
            x += 26.0;
        }
        let mut right_w = 0.0;
        if let Some((s, c)) = right {
            let f = self.font.clone();
            let l = self.lay(s, &f);
            right_w = l.width + 8.0;
            let ly = r.y + (ROW_H - l.height) / 2.0;
            self.text_at(l.clone(), self.w - self.pad - l.width, ly, c);
        }
        let f = self.font.clone();
        let l = self.lay(label, &f);
        let ly = r.y + (ROW_H - l.height) / 2.0;
        let clip = Rect::new(x, r.y, (self.w - self.pad - right_w - x).max(0.0), ROW_H);
        self.ops.push(Op::Text(l, x, ly, if active { self.t.blue } else { col }, clip));
        self.y += ROW_H + 2.0;
        r
    }

    /// Horizontal bar, `frac` in 0..1.
    pub fn progress(&mut self, frac: f32, col: Color, h: f32) {
        let r = Rect::new(self.pad, self.y, self.inner(), h);
        self.ops.push(Op::Rect(r, Corners::all(h / 2.0), self.t.bg_dark));
        let fw = (r.w * frac.clamp(0.0, 1.0)).max(if frac > 0.0 { h } else { 0.0 });
        if fw > 0.0 {
            self.ops.push(Op::Rect(Rect::new(r.x, r.y, fw, h), Corners::all(h / 2.0), col));
        }
        self.y += h + 6.0;
    }


    /// Slider in the horizontal span `x..x+w`, vertically centred on `self.y + 4`.
    pub fn slider_at(&mut self, x: f32, w: f32, frac: f32, col: Color, action: PAction) {
        let h = 6.0;
        let hit = Rect::new(x, self.y - 8.0, w, h + 16.0);
        let hov = self.pointer.is_some_and(|p| hit.contains(p));
        self.hits.push(Hit { rect: hit, action, right: None, focusable: false, slider: true });
        let r = Rect::new(x, self.y, w, h);
        self.ops.push(Op::Rect(r, Corners::all(h / 2.0), self.t.bg_dark));
        let f = frac.clamp(0.0, 1.0);
        self.ops.push(Op::Rect(Rect::new(r.x, r.y, (r.w * f).max(h), h), Corners::all(h / 2.0), col));
        let knob = if hov { 8.0 } else { 7.0 };
        let kx = r.x + (r.w * f).max(h / 2.0).min(r.w - h / 2.0);
        self.ops.push(Op::Rect(Rect::new(kx - knob, r.y + h / 2.0 - knob, 2.0 * knob, 2.0 * knob), Corners::all(knob), self.t.fg));
    }

    /// Small clickable glyph (icon button) at (x, y); returns its rect.
    pub fn glyph_button(&mut self, x: f32, y: f32, g: &str, col: Color, hover_col: Color, action: PAction) -> Rect {
        let f = self.icon.clone();
        let l = self.lay(g, &f);
        let r = Rect::new(x - 4.0, y - 4.0, l.width + 8.0, l.height + 8.0);
        let hov = self.hit(r, action, None, false);
        self.text_at(l, x, y, if hov { hover_col } else { col });
        r
    }

    /// Framed graph: `bars` behind, `areas` on top.
    pub fn graph(&mut self, bars: Option<(Vec<f32>, Color)>, areas: &[(Vec<f32>, Color)], h: f32) {
        let r = Rect::new(self.pad, self.y, self.inner(), h);
        self.ops.push(Op::Rect(r, Corners::all(6.0), self.t.bg_dark));
        let g = r.inset(4.0, 4.0);
        if let Some((v, c)) = bars {
            self.ops.push(Op::Bars(g, v, c));
        }
        for (v, c) in areas {
            self.ops.push(Op::Graph(g, v.clone(), *c));
        }
        self.y += h + 8.0;
    }

    /// Equal-width buttons in one row: (label, action, text colour, filled background).
    pub fn buttons(&mut self, items: &[(&str, PAction, Color, Option<Color>)]) {
        if items.is_empty() {
            return;
        }
        let gap = 8.0;
        let bw = (self.inner() - gap * (items.len() - 1) as f32) / items.len() as f32;
        let mut x = self.pad;
        for (label, action, col, fill) in items {
            let r = Rect::new(x, self.y, bw, ROW_H);
            let hov = self.hit(r, action.clone(), None, true);
            let bg = match fill {
                Some(_) if hov => self.t.red,
                Some(f) => *f,
                None if hov => self.t.bg_highlight,
                None => self.t.bg_dark,
            };
            self.ops.push(Op::Rect(r, Corners::all(6.0), bg));
            let f = self.font.clone();
            let l = self.lay(label, &f);
            self.ops.push(Op::Text(l.clone(), r.x + (bw - l.width) / 2.0, r.y + (ROW_H - l.height) / 2.0, *col, r));
            x += bw + gap;
        }
        self.y += ROW_H + 4.0;
    }

    /// Single-line text field (display only; editing lives in the popup state).
    pub fn input(&mut self, value: &str, placeholder: &str) {
        let r = Rect::new(self.pad, self.y, self.inner(), ROW_H);
        self.ops.push(Op::Rect(r, Corners::all(6.0), self.t.bg_dark));
        self.ops.push(Op::Stroke(r, Corners::all(6.0), 1.0, self.t.accent));
        let f = self.font.clone();
        let (s, col) = if value.is_empty() { (placeholder, self.t.fg_muted) } else { (value, self.t.fg) };
        let l = self.lay(s, &f);
        let inner = r.inset(10.0, 0.0);
        // Keep the caret end visible.
        let tx = if l.width > inner.w - 4.0 { inner.right() - 4.0 - l.width } else { inner.x };
        let ty = r.y + (ROW_H - l.height) / 2.0;
        let caret_x = if value.is_empty() { inner.x } else { tx + l.width + 1.0 };
        self.ops.push(Op::Text(l.clone(), tx, ty, col, inner));
        self.ops.push(Op::Rect(Rect::new(caret_x, ty, 1.5, l.height.max(14.0)), Corners::default(), self.t.fg));
        self.y += ROW_H + 6.0;
    }

    pub fn image(&mut self, pm: Rc<Pixmap>, r: Rect) {
        self.ops.push(Op::Image(pm, r));
    }

    pub fn rect(&mut self, r: Rect, k: Corners, c: Color) {
        self.ops.push(Op::Rect(r, k, c));
    }
}
