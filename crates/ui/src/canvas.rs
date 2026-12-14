use crate::geom::Rect;
use crate::text::{TextEngine, TextLayout};
use config::Color;
use tiny_skia::{FillRule, FilterQuality, Mask, Paint, PathBuilder, Pattern, Pixmap, PixmapMut, PixmapPaint, SpreadMode, Transform};

/// Per-corner radii: top-left, top-right, bottom-right, bottom-left.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Corners(pub f32, pub f32, pub f32, pub f32);

impl Corners {
    pub const fn all(r: f32) -> Self {
        Self(r, r, r, r)
    }
}

/// Paints in logical pixels onto a physical-pixel RGBA (premultiplied) buffer.
pub struct Canvas<'a> {
    pm: PixmapMut<'a>,
    scale: f32,
    /// Logical translation applied to everything drawn.
    off: (f32, f32),
    /// Optional clip: logical rect (offset already applied) and its mask.
    clip: Option<(Rect, Mask)>,
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p.anti_alias = true;
    p
}

impl<'a> Canvas<'a> {
    pub fn new(pm: PixmapMut<'a>, scale: f32) -> Self {
        Self { pm, scale, off: (0.0, 0.0), clip: None }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Translates subsequent drawing by (dx, dy) logical pixels (absolute, not cumulative).
    pub fn set_offset(&mut self, dx: f32, dy: f32) {
        self.off = (dx, dy);
    }

    /// Clips subsequent drawing to `r` (logical, under the current offset); `None` clears it.
    pub fn set_clip(&mut self, r: Option<Rect>) {
        self.clip = r.and_then(|r| {
            let r = Rect::new(r.x + self.off.0, r.y + self.off.1, r.w, r.h);
            let mut m = Mask::new(self.pm.width(), self.pm.height())?;
            let s = self.scale;
            let path = PathBuilder::from_rect(tiny_skia::Rect::from_xywh(r.x * s, r.y * s, r.w * s, r.h * s)?);
            m.fill_path(&path, FillRule::Winding, false, Transform::identity());
            Some((r, m))
        });
    }

    fn t(&self) -> Transform {
        let s = self.scale;
        Transform::from_row(s, 0.0, 0.0, s, self.off.0 * s, self.off.1 * s)
    }

    /// Concave fillet: the `r`×`r` square at `(x, y)` minus the quarter disc centred on its
    /// `corner` (0 = top-left, 1 = top-right, 2 = bottom-right, 3 = bottom-left).
    pub fn fill_fillet(&mut self, x: f32, y: f32, r: f32, corner: u8, c: Color) {
        let mut pb = PathBuilder::new();
        push_fillet(&mut pb, x, y, r, corner);
        if let Some(path) = pb.finish() {
            self.pm.fill_path(&path, &paint(c), FillRule::Winding, self.t(), self.clip.as_ref().map(|(_, m)| m));
        }
    }

    /// A rounded `body` wearing a `tab` on its top (`tab_above`) or bottom edge, as one shape:
    /// the tab's outer corners are rounded and concave `feet` blend it into the body. One path,
    /// so translucent colours don't double up where the parts meet.
    /// `far` rounds the body corners on the side away from the tab.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_tabbed(&mut self, body: Rect, tab: Rect, radius: f32, feet: f32, tab_above: bool, far: f32, c: Color) {
        let mut pb = PathBuilder::new();
        // Near a body side the tab leaves less room: shrink that body corner and foot.
        let room_l = (tab.x - body.x).max(0.0);
        let room_r = (body.right() - tab.right()).max(0.0);
        let (cl, cr) = (radius.min(room_l), radius.min(room_r));
        let (fl, fr) = (feet.min(room_l - cl).max(0.0), feet.min(room_r - cr).max(0.0));
        let k = if tab_above { Corners(cl, cr, far, far) } else { Corners(far, far, cr, cl) };
        if let Some(p) = rrect_path(body, k) {
            pb.push_path(&p);
        }
        // The tab overlaps the body by 1 px so no seam shows.
        let (tr, tk) = if tab_above {
            (Rect::new(tab.x, tab.y, tab.w, tab.h + 1.0), Corners(radius, radius, 0.0, 0.0))
        } else {
            (Rect::new(tab.x, tab.y - 1.0, tab.w, tab.h + 1.0), Corners(0.0, 0.0, radius, radius))
        };
        if let Some(p) = rrect_path(tr, tk) {
            pb.push_path(&p);
        }
        if tab_above {
            push_fillet(&mut pb, tab.x - fl, body.y - fl, fl, 0);
            push_fillet(&mut pb, tab.right(), body.y - fr, fr, 1);
        } else {
            push_fillet(&mut pb, tab.x - fl, body.bottom(), fl, 3);
            push_fillet(&mut pb, tab.right(), body.bottom(), fr, 2);
        }
        if let Some(path) = pb.finish() {
            self.pm.fill_path(&path, &paint(c), FillRule::Winding, self.t(), self.clip.as_ref().map(|(_, m)| m));
        }
    }

    /// Logical size.
    pub fn size(&self) -> (f32, f32) {
        (self.pm.width() as f32 / self.scale, self.pm.height() as f32 / self.scale)
    }

    pub fn clear(&mut self, c: Color) {
        let mut col = tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a);
        col.apply_opacity(1.0);
        self.pm.fill(col);
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        self.fill_rrect(r, Corners::default(), c);
    }

    pub fn fill_rrect(&mut self, r: Rect, k: Corners, c: Color) {
        if let Some(path) = rrect_path(r, k) {
            self.pm.fill_path(&path, &paint(c), FillRule::Winding, self.t(), self.clip.as_ref().map(|(_, m)| m));
        }
    }

    pub fn stroke_rrect(&mut self, r: Rect, k: Corners, width: f32, c: Color) {
        self.stroke_rrect_transformed(r, k, width, c, Transform::identity());
    }

    /// `fill_rrect` with `t` (logical) applied before the canvas offset/scale.
    pub fn fill_rrect_transformed(&mut self, r: Rect, k: Corners, c: Color, t: Transform) {
        if let Some(path) = rrect_path(r, k) {
            self.pm.fill_path(&path, &paint(c), FillRule::Winding, self.t().pre_concat(t), self.clip.as_ref().map(|(_, m)| m));
        }
    }

    /// `stroke_rrect` with `t` (logical) applied before the canvas offset/scale.
    pub fn stroke_rrect_transformed(&mut self, r: Rect, k: Corners, width: f32, c: Color, t: Transform) {
        if let Some(path) = rrect_path(r.inset(width / 2.0, width / 2.0), k) {
            let stroke = tiny_skia::Stroke { width, ..Default::default() };
            self.pm.stroke_path(&path, &paint(c), &stroke, self.t().pre_concat(t), self.clip.as_ref().map(|(_, m)| m));
        }
    }

    /// Filled area under a polyline of `values` in 0..=1, spread across `r`.
    pub fn fill_graph(&mut self, r: Rect, values: &[f32], c: Color) {
        if values.len() < 2 || values.iter().all(|v| *v <= 0.0) {
            return;
        }
        let step = r.w / (values.len() - 1) as f32;
        let mut pb = PathBuilder::new();
        pb.move_to(r.x, r.bottom());
        for (i, v) in values.iter().enumerate() {
            pb.line_to(r.x + i as f32 * step, r.bottom() - v.clamp(0.0, 1.0) * r.h);
        }
        pb.line_to(r.right(), r.bottom());
        pb.close();
        if let Some(path) = pb.finish() {
            self.pm.fill_path(&path, &paint(c), FillRule::Winding, self.t(), self.clip.as_ref().map(|(_, m)| m));
        }
    }

    /// Bar chart: one bar per value (0..1), evenly spaced across `r`.
    pub fn fill_bars(&mut self, r: Rect, values: &[f32], c: Color) {
        if values.is_empty() {
            return;
        }
        let slot = r.w / values.len() as f32;
        let gap = (slot * 0.3).min(1.0);
        for (i, v) in values.iter().enumerate() {
            let h = v.clamp(0.0, 1.0) * r.h;
            if h > 0.0 {
                self.fill_rect(Rect::new(r.x + i as f32 * slot, r.bottom() - h, slot - gap, h), c);
            }
        }
    }

    /// Draws `pm` (physical pixels) into the logical rect `r`, resampling if sizes differ.
    pub fn pixmap(&mut self, pm: &Pixmap, r: Rect) {
        let (sx, sy) = (r.w * self.scale / pm.width() as f32, r.h * self.scale / pm.height() as f32);
        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
        let t = Transform::from_row(sx, 0.0, 0.0, sy, (r.x + self.off.0) * self.scale, (r.y + self.off.1) * self.scale);
        self.pm.draw_pixmap(0, 0, pm.as_ref(), &paint, t, self.clip.as_ref().map(|(_, m)| m));
    }

    /// Draws `pm` scaled into `r`, clipped to corners of `radius`, at `opacity` (bilinear).
    pub fn pixmap_rounded(&mut self, pm: &Pixmap, r: Rect, radius: f32, opacity: f32) {
        self.pixmap_transformed(pm, r, radius, opacity, Transform::identity());
    }

    /// `pixmap_rounded` with `t` (logical) applied to the card before the canvas offset/scale.
    pub fn pixmap_transformed(&mut self, pm: &Pixmap, r: Rect, radius: f32, opacity: f32, t: Transform) {
        if pm.width() == 0 || pm.height() == 0 || opacity <= 0.0 {
            return;
        }
        let Some(path) = rrect_path(r, Corners::all(radius)) else { return };
        // Pattern space: pixmap pixels -> `r` (path space); fill_path appends the paint transform.
        let pt = Transform::from_row(r.w / pm.width() as f32, 0.0, 0.0, r.h / pm.height() as f32, r.x, r.y);
        let paint = Paint {
            shader: Pattern::new(pm.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, opacity, pt),
            anti_alias: true,
            ..Default::default()
        };
        self.pm.fill_path(&path, &paint, FillRule::Winding, self.t().pre_concat(t), self.clip.as_ref().map(|(_, m)| m));
    }

    /// Draws a laid-out text block with its top-left at (`x`, `y`).
    pub fn text(&mut self, engine: &mut TextEngine, layout: &TextLayout, x: f32, y: f32, c: Color) {
        let full = Rect::new(0.0, 0.0, f32::MAX / 4.0, f32::MAX / 4.0);
        self.text_clipped(engine, layout, x, y, c, full);
    }

    /// Like `text`, but only pixels inside the logical rect `clip` are drawn.
    pub fn text_clipped(&mut self, engine: &mut TextEngine, layout: &TextLayout, x: f32, y: f32, c: Color, clip: Rect) {
        let (x, y) = (x + self.off.0, y + self.off.1);
        let mut clip = Rect::new(clip.x + self.off.0, clip.y + self.off.1, clip.w, clip.h);
        if let Some((c, _)) = &self.clip {
            let (x0, y0) = (clip.x.max(c.x), clip.y.max(c.y));
            clip = Rect::new(x0, y0, (clip.right().min(c.right()) - x0).max(0.0), (clip.bottom().min(c.bottom()) - y0).max(0.0));
        }
        let (w, h) = (self.pm.width() as i32, self.pm.height() as i32);
        let s = self.scale;
        let (cx0, cy0) = ((clip.x * s).floor() as i32, (clip.y * s).floor() as i32);
        let (cx1, cy1) = ((clip.right() * s).ceil().min(w as f32) as i32, (clip.bottom() * s).ceil().min(h as f32) as i32);
        let data = self.pm.data_mut();
        engine.rasterize(layout, x * s, y * s, s, |px, py, alpha, rgba| {
            if px < cx0.max(0) || py < cy0.max(0) || px >= cx1 || py >= cy1 {
                return;
            }
            let (sr, sg, sb, sa) = match rgba {
                Some([r, g, b, a]) => (r, g, b, a),
                None => (c.r, c.g, c.b, ((alpha as u16 * c.a as u16) / 255) as u8),
            };
            blend(&mut data[((py * w + px) * 4) as usize..][..4], sr, sg, sb, sa);
        });
    }
}

/// Source-over of a straight-alpha colour onto a premultiplied RGBA pixel.
fn blend(dst: &mut [u8], r: u8, g: u8, b: u8, a: u8) {
    if a == 0 {
        return;
    }
    let a32 = a as u32;
    let inv = 255 - a32;
    let mix = |s: u8, d: u8| ((s as u32 * a32 + d as u32 * inv + 127) / 255) as u8;
    dst[0] = mix(r, dst[0]);
    dst[1] = mix(g, dst[1]);
    dst[2] = mix(b, dst[2]);
    dst[3] = (a32 + (dst[3] as u32 * inv + 127) / 255) as u8;
}

/// Appends a concave fillet (see [`Canvas::fill_fillet`]) as a closed subpath.
fn push_fillet(pb: &mut PathBuilder, x: f32, y: f32, r: f32, corner: u8) {
    if r <= 0.0 {
        return;
    }
    const K: f32 = 0.552_284_8;
    // Unit shape with the centre at bottom-left (0, 1), then mirrored into place.
    let (fx, fy) = match corner {
        0 => (false, true),
        1 => (true, true),
        2 => (true, false),
        _ => (false, false),
    };
    let m = |ux: f32, uy: f32| {
        let ux = if fx { 1.0 - ux } else { ux };
        let uy = if fy { 1.0 - uy } else { uy };
        (x + ux * r, y + uy * r)
    };
    let (a, b) = m(0.0, 0.0);
    pb.move_to(a, b);
    let (a, b) = m(1.0, 0.0);
    pb.line_to(a, b);
    let (a, b) = m(1.0, 1.0);
    pb.line_to(a, b);
    let (p1, p2, p3) = (m(1.0, 1.0 - K), m(K, 0.0), m(0.0, 0.0));
    pb.cubic_to(p1.0, p1.1, p2.0, p2.1, p3.0, p3.1);
    pb.close();
}

fn rrect_path(r: Rect, k: Corners) -> Option<tiny_skia::Path> {
    if r.w <= 0.0 || r.h <= 0.0 {
        return None;
    }
    let max = r.w.min(r.h) / 2.0;
    let (tl, tr, br, bl) = (k.0.min(max), k.1.min(max), k.2.min(max), k.3.min(max));
    // Cubic approximation constant for quarter circles.
    const K: f32 = 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(r.x + tl, r.y);
    pb.line_to(r.right() - tr, r.y);
    pb.cubic_to(r.right() - tr + tr * K, r.y, r.right(), r.y + tr - tr * K, r.right(), r.y + tr);
    pb.line_to(r.right(), r.bottom() - br);
    pb.cubic_to(r.right(), r.bottom() - br + br * K, r.right() - br + br * K, r.bottom(), r.right() - br, r.bottom());
    pb.line_to(r.x + bl, r.bottom());
    pb.cubic_to(r.x + bl - bl * K, r.bottom(), r.x, r.bottom() - bl + bl * K, r.x, r.bottom() - bl);
    pb.line_to(r.x, r.y + tl);
    pb.cubic_to(r.x, r.y + tl - tl * K, r.x + tl - tl * K, r.y, r.x + tl, r.y);
    pb.close();
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_opaque_and_half() {
        let mut px = [0u8, 0, 0, 0];
        blend(&mut px, 255, 0, 0, 255);
        assert_eq!(px, [255, 0, 0, 255]);
        let mut px = [0u8, 0, 255, 255];
        blend(&mut px, 255, 0, 0, 128);
        assert_eq!(px[3], 255);
        assert!(px[0] > 120 && px[2] > 120);
    }

    #[test]
    fn pixmap_rounded_clips_corners_and_offsets() {
        let mut src = Pixmap::new(4, 4).unwrap();
        src.fill(tiny_skia::Color::from_rgba8(0, 255, 0, 255));
        let mut buf = vec![0u8; 40 * 40 * 4];
        let pm = PixmapMut::from_bytes(&mut buf, 40, 40).unwrap();
        let mut c = Canvas::new(pm, 2.0);
        c.set_offset(5.0, 5.0);
        c.pixmap_rounded(&src, Rect::new(0.0, 0.0, 10.0, 10.0), 4.0, 1.0);
        let px = |x: usize, y: usize| &buf[(y * 40 + x) * 4..][..4];
        // Physical card spans 10..30; the corner is cut, the centre is opaque green.
        assert_eq!(px(10, 10)[3], 0);
        assert_eq!(px(20, 20), &[0, 255, 0, 255]);
        assert_eq!(px(9, 20)[3], 0);
    }

    #[test]
    fn transformed_applies_before_canvas_scale() {
        let mut buf = vec![0u8; 20 * 20 * 4];
        let pm = PixmapMut::from_bytes(&mut buf, 20, 20).unwrap();
        let mut c = Canvas::new(pm, 2.0);
        let white = Color::rgba(255, 255, 255, 255);
        c.fill_rrect_transformed(Rect::new(0.0, 0.0, 2.0, 2.0), Corners::default(), white, Transform::from_translate(5.0, 0.0));
        // Logical (5..7, 0..2) -> physical (10..14, 0..4).
        assert_eq!(buf[(20 + 11) * 4 + 3], 255);
        assert_eq!(buf[(20 + 3) * 4 + 3], 0);
    }

    #[test]
    fn fills_scaled() {
        let mut buf = vec![0u8; 20 * 20 * 4];
        let pm = PixmapMut::from_bytes(&mut buf, 20, 20).unwrap();
        let mut c = Canvas::new(pm, 2.0);
        assert_eq!(c.size(), (10.0, 10.0));
        c.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), Color::rgba(255, 255, 255, 255));
        // (9,9) physical is inside the 10x10 physical square, (11,11) is not.
        assert_eq!(buf[(9 * 20 + 9) * 4 + 3], 255);
        assert_eq!(buf[(11 * 20 + 11) * 4 + 3], 0);
    }
}
