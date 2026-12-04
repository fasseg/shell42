//! Raster image loading (PNG/JPEG) and high-quality resampling. Pixels are premultiplied RGBA.

use std::borrow::Cow;
use std::path::Path;
use tiny_skia::{FilterQuality, IntSize, Pixmap, PixmapPaint, Transform};
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

/// Largest accepted side in pixels.
const MAX_SIDE: u32 = 16384;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG_MAGIC: &[u8] = &[0xff, 0xd8, 0xff];

/// Loads a PNG or JPEG file (detected by magic bytes).
pub fn load(path: &Path) -> Option<Pixmap> {
    let data = std::fs::read(path).ok()?;
    let pm = decode(&data);
    if pm.is_none() {
        log::warn!("cannot decode image {}", path.display());
    }
    pm
}

/// Decodes PNG or JPEG bytes (detected by magic bytes).
pub fn decode(data: &[u8]) -> Option<Pixmap> {
    if data.starts_with(PNG_MAGIC) {
        decode_png(data)
    } else if data.starts_with(JPEG_MAGIC) {
        decode_jpeg(data)
    } else {
        None
    }
}

fn decode_png(data: &[u8]) -> Option<Pixmap> {
    // IHDR width/height (big-endian) at bytes 16..24; check before allocating.
    let dim = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if dim(16)? > MAX_SIDE || dim(20)? > MAX_SIDE {
        return None;
    }
    Pixmap::decode_png(data).ok()
}

fn decode_jpeg(data: &[u8]) -> Option<Pixmap> {
    let opts = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize);
    let mut dec = JpegDecoder::new_with_options(ZCursor::new(data), opts);
    dec.decode_headers().ok()?;
    let info = dec.info()?;
    let mut px = dec.decode().ok()?;
    // Opaque, so straight == premultiplied; force alpha in case a converter leaves it unset.
    for p in px.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    Pixmap::from_vec(px, IntSize::from_wh(info.width as u32, info.height as u32)?)
}

/// Scales `src` to fill `w`×`h` (aspect kept) and centre-crops to exactly that size.
pub fn cover(src: &Pixmap, w: u32, h: u32) -> Option<Pixmap> {
    let (w, h) = (w.max(1), h.max(1));
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let k = (w as f32 / sw).max(h as f32 / sh);
    // Source size that, scaled by `k`, just covers the target; halve down towards it.
    let need = ((sw * k).ceil().max(1.0) as u32, (sh * k).ceil().max(1.0) as u32);
    let cur = halve_to(src, need.0, need.1)?;
    let (cw, ch) = (cur.width() as f32, cur.height() as f32);
    let k = (w as f32 / cw).max(h as f32 / ch);
    let (dx, dy) = ((w as f32 - cw * k) / 2.0, (h as f32 - ch * k) / 2.0);
    draw(&cur, w, h, Transform::from_row(k, 0.0, 0.0, k, dx, dy))
}

/// Fits `src` within `max_w`×`max_h` keeping aspect; never upscales.
pub fn downscale(src: &Pixmap, max_w: u32, max_h: u32) -> Option<Pixmap> {
    let (sw, sh) = (src.width(), src.height());
    let k = (max_w as f32 / sw as f32).min(max_h as f32 / sh as f32);
    if k >= 1.0 {
        return Some(src.clone());
    }
    let tw = ((sw as f32 * k).round() as u32).clamp(1, max_w.max(1));
    let th = ((sh as f32 * k).round() as u32).clamp(1, max_h.max(1));
    let cur = halve_to(src, tw, th)?;
    let (sx, sy) = (tw as f32 / cur.width() as f32, th as f32 / cur.height() as f32);
    draw(&cur, tw, th, Transform::from_scale(sx, sy))
}

/// Bicubic draw of `src` into a new `w`×`h` pixmap.
fn draw(src: &Pixmap, w: u32, h: u32, t: Transform) -> Option<Pixmap> {
    let mut out = Pixmap::new(w, h)?;
    let paint = PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() };
    out.draw_pixmap(0, 0, src.as_ref(), &paint, t, None);
    Some(out)
}

/// Box-halves `src` while the result still covers `w`×`h`, so the final resample is <= 2×.
fn halve_to(src: &Pixmap, w: u32, h: u32) -> Option<Cow<'_, Pixmap>> {
    let mut cur = Cow::Borrowed(src);
    while cur.width() / 2 >= w && cur.height() / 2 >= h {
        cur = Cow::Owned(halve(&cur)?);
    }
    Some(cur)
}

/// 2×2 box filter (odd trailing row/column dropped).
fn halve(src: &Pixmap) -> Option<Pixmap> {
    let (w, h) = (src.width() / 2, src.height() / 2);
    let mut out = Pixmap::new(w, h)?;
    let sw = src.width() as usize;
    let s = src.data();
    let d = out.data_mut();
    for y in 0..h as usize {
        let (r0, r1) = (2 * y * sw * 4, (2 * y + 1) * sw * 4);
        for x in 0..w as usize {
            let (a, b) = (r0 + 8 * x, r1 + 8 * x);
            let o = (y * w as usize + x) * 4;
            for c in 0..4 {
                let sum = s[a + c] as u32 + s[a + 4 + c] as u32 + s[b + c] as u32 + s[b + 4 + c] as u32;
                d[o + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32) -> Pixmap {
        let mut pm = Pixmap::new(w, h).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(200, 100, 50, 255));
        pm
    }

    #[test]
    fn downscale_keeps_aspect() {
        let pm = downscale(&solid(4000, 2000), 500, 500).unwrap();
        assert_eq!((pm.width(), pm.height()), (500, 250));
        let pm = downscale(&solid(1000, 3000), 400, 300).unwrap();
        assert_eq!((pm.width(), pm.height()), (100, 300));
        // Colour survives halving + bicubic.
        let p = pm.pixel(50, 150).unwrap();
        assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (200, 100, 50, 255));
    }

    #[test]
    fn downscale_never_upscales() {
        let pm = downscale(&solid(100, 50), 400, 400).unwrap();
        assert_eq!((pm.width(), pm.height()), (100, 50));
    }

    #[test]
    fn cover_crops_exactly() {
        for (sw, sh, w, h) in [(4000, 2000, 300, 300), (1000, 3000, 640, 360), (10, 10, 50, 20), (1920, 1080, 1920, 1080)] {
            let pm = cover(&solid(sw, sh), w, h).unwrap();
            assert_eq!((pm.width(), pm.height()), (w, h));
            // Fully covered: corners opaque.
            assert_eq!(pm.pixel(0, 0).unwrap().alpha(), 255);
            assert_eq!(pm.pixel(w - 1, h - 1).unwrap().alpha(), 255);
        }
    }

    #[test]
    fn halve_averages_premultiplied() {
        let mut pm = Pixmap::new(2, 2).unwrap();
        pm.data_mut().copy_from_slice(&[255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0]);
        let h = halve(&pm).unwrap();
        assert_eq!(h.data(), &[128, 0, 0, 128]);
    }

    #[test]
    fn sniffs_png() {
        let png = solid(3, 2).encode_png().unwrap();
        let pm = decode(&png).unwrap();
        assert_eq!((pm.width(), pm.height()), (3, 2));
        assert!(decode(b"not an image").is_none());
        assert!(decode(&png[..20]).is_none());
    }

    #[test]
    fn rejects_huge_png_header() {
        let mut png = solid(1, 1).encode_png().unwrap();
        png[16..20].copy_from_slice(&20000u32.to_be_bytes());
        assert!(decode(&png).is_none());
    }

    #[test]
    fn sniffs_jpeg_variants() {
        let rgb = decode(include_bytes!("../testdata/rgb.jpg")).unwrap();
        assert_eq!((rgb.width(), rgb.height()), (4, 2));
        let p = rgb.pixel(1, 1).unwrap();
        assert!(p.red() > 240 && p.green() < 16 && p.alpha() == 255);
        let gray = decode(include_bytes!("../testdata/gray.jpg")).unwrap();
        let p = gray.pixel(0, 0).unwrap();
        assert!(p.red().abs_diff(128) < 8 && p.red() == p.blue() && p.alpha() == 255);
        let cmyk = decode(include_bytes!("../testdata/cmyk.jpg")).unwrap();
        assert_eq!((cmyk.width(), cmyk.height(), cmyk.pixel(0, 0).unwrap().alpha()), (2, 2, 255));
    }
}
