use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Weight, Wrap};
use std::collections::HashMap;
use std::rc::Rc;

/// Font selection in logical pixels.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Font {
    pub family: String,
    /// Size in 1/100 logical px (hashable).
    size_centi: u32,
    pub weight: u16,
}

impl Font {
    pub fn new(family: &str, size: f32) -> Self {
        Self { family: family.to_owned(), size_centi: (size * 100.0).round() as u32, weight: 400 }
    }

    pub fn bold(mut self) -> Self {
        self.weight = 700;
        self
    }

    pub fn sized(mut self, size: f32) -> Self {
        self.size_centi = (size * 100.0).round() as u32;
        self
    }

    pub fn size(&self) -> f32 {
        self.size_centi as f32 / 100.0
    }
}

/// Shaped single-paragraph text with its logical extent.
pub struct TextLayout {
    buffer: Buffer,
    pub width: f32,
    pub height: f32,
}

/// Shaping + glyph rasterisation with caches. Glyph images are cached per physical size by
/// `SwashCache`; shaped layouts are cached by (text, font) and dropped wholesale when the cache
/// grows past `MAX_LAYOUTS` (cheap, and keeps memory bounded without LRU bookkeeping).
pub struct TextEngine {
    fs: FontSystem,
    glyphs: SwashCache,
    /// Key: text, font, wrap width (centi-px, 0 = none), max lines (0 = all).
    layouts: HashMap<(String, Font, u32, u8), Rc<TextLayout>>,
}

const MAX_LAYOUTS: usize = 1024;

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEngine {
    pub fn new() -> Self {
        Self { fs: FontSystem::new(), glyphs: SwashCache::new(), layouts: HashMap::new() }
    }

    pub fn layout(&mut self, text: &str, font: &Font) -> Rc<TextLayout> {
        self.layout_ex(text, font, None, 0)
    }

    /// Word-wrapped to `width`, at most `max_lines` lines (0 = unlimited).
    pub fn layout_wrapped(&mut self, text: &str, font: &Font, width: f32, max_lines: u8) -> Rc<TextLayout> {
        self.layout_ex(text, font, Some(width.max(1.0)), max_lines)
    }

    fn layout_ex(&mut self, text: &str, font: &Font, width: Option<f32>, max_lines: u8) -> Rc<TextLayout> {
        let key = (text.to_owned(), font.clone(), width.map_or(0, |w| (w * 100.0) as u32), max_lines);
        if let Some(l) = self.layouts.get(&key) {
            return l.clone();
        }
        if self.layouts.len() >= MAX_LAYOUTS {
            self.layouts.clear();
        }
        let size = font.size();
        let mut buffer = Buffer::new(&mut self.fs, Metrics::new(size, (size * 1.25).ceil()));
        let line_h = (size * 1.25).ceil();
        buffer.set_wrap(if width.is_some() { Wrap::WordOrGlyph } else { Wrap::None });
        buffer.set_size(width, (max_lines > 0).then_some(line_h * max_lines as f32));
        let attrs = Attrs::new().family(Family::Name(&font.family)).weight(Weight(font.weight));
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fs, false);
        let (mut width, mut height) = (0.0f32, 0.0f32);
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            height = height.max(run.line_top + run.line_height);
        }
        let l = Rc::new(TextLayout { buffer, width, height });
        self.layouts.insert(key, l.clone());
        l
    }

    /// Calls `f(x, y, coverage, colour)` for every covered physical pixel. `colour` is set for
    /// colour glyphs (emoji); otherwise `coverage` is the mask value.
    pub(crate) fn rasterize(
        &mut self,
        layout: &TextLayout,
        ox: f32,
        oy: f32,
        scale: f32,
        mut f: impl FnMut(i32, i32, u8, Option<[u8; 4]>),
    ) {
        for run in layout.buffer.layout_runs() {
            for g in run.glyphs {
                let pg = g.physical((ox, oy + run.line_y * scale), scale);
                let Some(img) = self.glyphs.get_image(&mut self.fs, pg.cache_key) else { continue };
                let p = img.placement;
                let (x0, y0) = (pg.x + p.left, pg.y - p.top);
                let w = p.width as usize;
                for j in 0..p.height as usize {
                    for i in 0..w {
                        let (x, y) = (x0 + i as i32, y0 + j as i32);
                        match img.content {
                            SwashContent::Mask => {
                                let a = img.data[j * w + i];
                                if a != 0 {
                                    f(x, y, a, None);
                                }
                            }
                            SwashContent::Color => {
                                let o = (j * w + i) * 4;
                                let px = [img.data[o], img.data[o + 1], img.data[o + 2], img.data[o + 3]];
                                if px[3] != 0 {
                                    f(x, y, 255, Some(px));
                                }
                            }
                            SwashContent::SubpixelMask => {
                                let a = img.data[(j * w + i) * 4 + 1];
                                if a != 0 {
                                    f(x, y, a, None);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
