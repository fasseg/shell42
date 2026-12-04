//! Icon rasterisation. SVGs are rendered at their final physical size (no resampling blur).

use tiny_skia::{Pixmap, Transform};

/// Renders SVG `data` into a `size`×`size` pixmap, preserving aspect ratio, centred.
pub fn svg(data: &[u8], size: u32) -> Option<Pixmap> {
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).ok()?;
    let mut pm = Pixmap::new(size.max(1), size.max(1))?;
    let s = tree.size();
    let k = size as f32 / s.width().max(s.height());
    let (dx, dy) = ((size as f32 - s.width() * k) / 2.0, (size as f32 - s.height() * k) / 2.0);
    resvg::render(&tree, Transform::from_row(k, 0.0, 0.0, k, dx, dy), &mut pm.as_mut());
    Some(pm)
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders_svg() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##;
        let pm = super::svg(svg, 20).unwrap();
        assert_eq!(pm.width(), 20);
        assert_eq!(pm.pixel(10, 10).unwrap().red(), 255);
    }
}
