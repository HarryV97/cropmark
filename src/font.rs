//! Text measurement and rasterisation on top of fontdue, with a glyph cache.

use crate::color::Rgba;
use crate::geom::RectI;
use fontdue::{Font, FontSettings, Metrics};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

struct Glyph {
    m: Metrics,
    cov: Vec<u8>,
}

pub struct Fonts {
    regular: Font,
    bold: Option<Font>,
    cache: RefCell<HashMap<(bool, char, u32), Rc<Glyph>>>,
}

pub struct LineMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_height: f32,
}

impl Fonts {
    pub fn from_bytes(regular: &[u8], bold: Option<&[u8]>) -> Option<Fonts> {
        let regular = Font::from_bytes(regular, FontSettings::default()).ok()?;
        let bold = bold.and_then(|b| Font::from_bytes(b, FontSettings::default()).ok());
        Some(Fonts { regular, bold, cache: RefCell::new(HashMap::new()) })
    }

    /// Load the system UI font. Returns `None` if no usable font file is found.
    pub fn load_system() -> Option<Fonts> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        if let Ok(windir) = std::env::var("WINDIR").or_else(|_| std::env::var("SystemRoot")) {
            let f = format!("{windir}\\Fonts\\");
            pairs.push((format!("{f}segoeui.ttf"), format!("{f}seguisb.ttf")));
            pairs.push((format!("{f}arial.ttf"), format!("{f}arialbd.ttf")));
            pairs.push((format!("{f}tahoma.ttf"), format!("{f}tahomabd.ttf")));
        }
        // Development fallbacks: native Linux paths, and the same paths as seen from Wine.
        for root in ["", "Z:"] {
            let l = format!("{root}/usr/share/fonts/truetype/liberation/");
            pairs.push((format!("{l}LiberationSans-Regular.ttf"), format!("{l}LiberationSans-Bold.ttf")));
            let d = format!("{root}/usr/share/fonts/truetype/dejavu/");
            pairs.push((format!("{d}DejaVuSans.ttf"), format!("{d}DejaVuSans-Bold.ttf")));
        }
        for (regular, bold) in pairs {
            if let Ok(r) = std::fs::read(&regular) {
                let b = std::fs::read(&bold).ok();
                if let Some(f) = Fonts::from_bytes(&r, b.as_deref()) {
                    return Some(f);
                }
            }
        }
        None
    }

    fn face(&self, bold: bool) -> &Font {
        match (&self.bold, bold) {
            (Some(b), true) => b,
            _ => &self.regular,
        }
    }

    fn glyph(&self, ch: char, px: f32, bold: bool) -> Rc<Glyph> {
        let key = (bold, ch, (px * 4.0).round() as u32);
        if let Some(g) = self.cache.borrow().get(&key) {
            return g.clone();
        }
        let (m, cov) = self.face(bold).rasterize(ch, key.2 as f32 / 4.0);
        let g = Rc::new(Glyph { m, cov });
        let mut cache = self.cache.borrow_mut();
        // The cache only matters for UI text, so cap it rather than tracking usage.
        if cache.len() > 4096 {
            cache.clear();
        }
        cache.insert(key, g.clone());
        g
    }

    pub fn line_metrics(&self, px: f32, bold: bool) -> LineMetrics {
        match self.face(bold).horizontal_line_metrics(px) {
            Some(m) => LineMetrics { ascent: m.ascent, descent: -m.descent, line_height: m.new_line_size },
            None => LineMetrics { ascent: px * 0.8, descent: px * 0.2, line_height: px * 1.2 },
        }
    }

    /// Advance width of a single line of text.
    pub fn measure(&self, text: &str, px: f32, bold: bool) -> f32 {
        let face = self.face(bold);
        text.chars().map(|c| face.metrics(c, px).advance_width).sum()
    }

    /// Draw one line of text with its baseline at `baseline`. Returns the advance width.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        buf: &mut [u8],
        bw: i32,
        bh: i32,
        clip: RectI,
        x: f32,
        baseline: f32,
        text: &str,
        px: f32,
        bold: bool,
        color: Rgba,
    ) -> f32 {
        let clip = clip.intersect(&RectI::new(0, 0, bw, bh));
        let mut pen = x;
        let base = baseline.round() as i32;
        for ch in text.chars() {
            let g = self.glyph(ch, px, bold);
            let gx = pen.round() as i32 + g.m.xmin;
            let gy = base - g.m.height as i32 - g.m.ymin;
            let (gw, gh) = (g.m.width as i32, g.m.height as i32);
            let r = RectI::new(gx, gy, gw, gh).intersect(&clip);
            if !r.is_empty() {
                for y in r.y..r.bottom() {
                    let crow = ((y - gy) * gw + (r.x - gx)) as usize;
                    let drow = (y as usize * bw as usize + r.x as usize) * 4;
                    for i in 0..r.w as usize {
                        let cov = g.cov[crow + i] as u32;
                        if cov != 0 {
                            blend_px(&mut buf[drow + i * 4..drow + i * 4 + 4], color, cov);
                        }
                    }
                }
            }
            pen += g.m.advance_width;
        }
        pen - x
    }
}

/// Source-over blend of `c` at `cov`/255 coverage onto one premultiplied BGRA pixel.
#[inline]
pub fn blend_px(d: &mut [u8], c: Rgba, cov: u32) {
    let a = cov * c.a as u32 / 255;
    if a == 0 {
        return;
    }
    let ia = 255 - a;
    d[0] = ((c.b as u32 * a + d[0] as u32 * ia + 127) / 255) as u8;
    d[1] = ((c.g as u32 * a + d[1] as u32 * ia + 127) / 255) as u8;
    d[2] = ((c.r as u32 * a + d[2] as u32 * ia + 127) / 255) as u8;
    d[3] = (a + (d[3] as u32 * ia + 127) / 255).min(255) as u8;
}
