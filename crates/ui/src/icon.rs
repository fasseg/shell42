//! Icon rasterisation. SVGs are rendered at their final physical size (no resampling blur).

use std::path::{Path, PathBuf};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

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

/// Resolves an icon name (or absolute path) in `extra_dir` first, then the icon theme.
pub fn lookup(name: &str, size: u16, theme: Option<&str>, extra_dir: Option<&Path>) -> Option<PathBuf> {
    if name.starts_with('/') {
        return Path::new(name).is_file().then(|| name.into());
    }
    if let Some(dir) = extra_dir {
        for ext in ["svg", "png"] {
            let p = dir.join(format!("{name}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let theme = theme.map(str::to_owned).or_else(freedesktop_icons::default_theme_gtk).unwrap_or_else(|| "hicolor".into());
    freedesktop_icons::lookup(name).with_size(size).with_theme(&theme).with_cache().find()
}

/// Loads an SVG or PNG file into a `px`×`px` pixmap.
pub fn load(path: &Path, px: u32) -> Option<Pixmap> {
    let data = std::fs::read(path).ok()?;
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) {
        svg(&data, px)
    } else {
        fit(&Pixmap::decode_png(&data).ok()?, px)
    }
}

/// SNI pixmap (ARGB32, network byte order, straight alpha) to a `px`×`px` pixmap.
pub fn from_argb_be(width: u32, height: u32, argb: &[u8], px: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(width, height)?;
    for (d, s) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(argb.as_chunks::<4>().0) {
        let a = s[0] as u32;
        let pre = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        *d = [pre(s[1]), pre(s[2]), pre(s[3]), s[0]];
    }
    fit(&pm, px)
}

/// Scales `src` into a `px`×`px` pixmap, preserving aspect ratio, centred.
fn fit(src: &Pixmap, px: u32) -> Option<Pixmap> {
    if src.width() == px && src.height() == px {
        return Some(src.clone());
    }
    let mut out = Pixmap::new(px.max(1), px.max(1))?;
    let k = px as f32 / src.width().max(src.height()) as f32;
    let (dx, dy) = ((px as f32 - src.width() as f32 * k) / 2.0, (px as f32 - src.height() as f32 * k) / 2.0);
    let paint = PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() };
    out.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_row(k, 0.0, 0.0, k, dx, dy), None);
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn argb_premultiplies() {
        let pm = super::from_argb_be(1, 1, &[128, 255, 0, 0], 1).unwrap();
        let p = pm.pixel(0, 0).unwrap();
        assert_eq!((p.red(), p.green(), p.alpha()), (128, 0, 128));
    }

    #[test]
    fn theme_lookup_finds_something() {
        // hicolor always exists on a desktop; absent icons must not panic.
        assert!(super::lookup("definitely-not-an-icon-xyz", 24, None, None).is_none());
    }

    #[test]
    fn renders_svg() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##;
        let pm = super::svg(svg, 20).unwrap();
        assert_eq!(pm.width(), 20);
        assert_eq!(pm.pixel(10, 10).unwrap().red(), 255);
    }
}
