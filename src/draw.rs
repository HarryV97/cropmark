//! A thin drawing surface over a BGRA buffer: fast rectangle fills for UI chrome and
//! tiny-skia for anti-aliased vector work.
//!
//! tiny-skia assumes RGBA byte order. Our buffers are BGRA, so every colour handed to it goes
//! through [`sk_color`], which swaps red and blue. Nothing else in the pipeline cares.

use crate::color::Rgba;
use crate::font::{blend_px, Fonts};
use crate::geom::{Pt, RectF, RectI};
use tiny_skia::{
    BlendMode, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, PixmapMut, Rect, Shader, Stroke,
    Transform,
};

pub fn sk_color(c: Rgba) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.b, c.g, c.r, c.a)
}

pub fn paint(c: Rgba) -> Paint<'static> {
    Paint { shader: Shader::SolidColor(sk_color(c)), blend_mode: BlendMode::SourceOver, anti_alias: true, force_hq_pipeline: false }
}

pub fn stroke(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }
}

pub fn rounded_rect_path(r: RectF, radius: f32) -> Option<Path> {
    let rad = radius.min(r.w * 0.5).min(r.h * 0.5).max(0.0);
    if rad <= 0.01 {
        return Rect::from_xywh(r.x, r.y, r.w, r.h).map(PathBuilder::from_rect);
    }
    // Control-point offset for approximating a quarter circle with a cubic.
    let k = rad * 0.5523;
    let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
    let mut pb = PathBuilder::new();
    pb.move_to(x0 + rad, y0);
    pb.line_to(x1 - rad, y0);
    pb.cubic_to(x1 - rad + k, y0, x1, y0 + rad - k, x1, y0 + rad);
    pb.line_to(x1, y1 - rad);
    pb.cubic_to(x1, y1 - rad + k, x1 - rad + k, y1, x1 - rad, y1);
    pb.line_to(x0 + rad, y1);
    pb.cubic_to(x0 + rad - k, y1, x0, y1 - rad + k, x0, y1 - rad);
    pb.line_to(x0, y0 + rad);
    pb.cubic_to(x0, y0 + rad - k, x0 + rad - k, y0, x0 + rad, y0);
    pb.close();
    pb.finish()
}

pub fn polyline_path(pts: &[Pt], close: bool) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let first = pts.first()?;
    pb.move_to(first.x, first.y);
    for p in &pts[1..] {
        pb.line_to(p.x, p.y);
    }
    if close {
        pb.close();
    }
    pb.finish()
}

pub struct Canvas<'a> {
    pub buf: &'a mut [u8],
    pub w: i32,
    pub h: i32,
}

impl<'a> Canvas<'a> {
    pub fn new(buf: &'a mut [u8], w: i32, h: i32) -> Self {
        debug_assert_eq!(buf.len(), w as usize * h as usize * 4);
        Self { buf, w, h }
    }

    pub fn bounds(&self) -> RectI {
        RectI::new(0, 0, self.w, self.h)
    }

    pub fn pixmap(&mut self) -> Option<PixmapMut<'_>> {
        PixmapMut::from_bytes(self.buf, self.w as u32, self.h as u32)
    }

    /// Pixel-aligned rectangle fill; blends if the colour is translucent.
    pub fn fill(&mut self, r: RectI, c: Rgba) {
        let r = r.intersect(&self.bounds());
        if r.is_empty() || c.a == 0 {
            return;
        }
        let px = [c.b, c.g, c.r, 255];
        for y in r.y..r.bottom() {
            let row = (y as usize * self.w as usize + r.x as usize) * 4;
            let line = &mut self.buf[row..row + r.w as usize * 4];
            if c.a == 255 {
                for p in line.chunks_exact_mut(4) {
                    p.copy_from_slice(&px);
                }
            } else {
                for p in line.chunks_exact_mut(4) {
                    blend_px(p, c, 255);
                }
            }
        }
    }

    /// Rectangle outline drawn inside `r`, `t` pixels thick.
    pub fn frame(&mut self, r: RectI, t: i32, c: Rgba) {
        if r.w <= 2 * t || r.h <= 2 * t {
            self.fill(r, c);
            return;
        }
        self.fill(RectI::new(r.x, r.y, r.w, t), c);
        self.fill(RectI::new(r.x, r.bottom() - t, r.w, t), c);
        self.fill(RectI::new(r.x, r.y + t, t, r.h - 2 * t), c);
        self.fill(RectI::new(r.right() - t, r.y + t, t, r.h - 2 * t), c);
    }

    /// Halve the brightness of every pixel in `r`.
    pub fn dim(&mut self, r: RectI) {
        let r = r.intersect(&self.bounds());
        for y in r.y..r.bottom() {
            let row = (y as usize * self.w as usize + r.x as usize) * 4;
            for p in self.buf[row..row + r.w as usize * 4].chunks_exact_mut(4) {
                p[0] >>= 1;
                p[1] >>= 1;
                p[2] >>= 1;
            }
        }
    }

    pub fn fill_path(&mut self, path: &Path, c: Rgba) {
        self.fill_path_ts(path, c, Transform::identity());
    }

    pub fn fill_path_ts(&mut self, path: &Path, c: Rgba, ts: Transform) {
        if let Some(mut pm) = self.pixmap() {
            pm.fill_path(path, &paint(c), FillRule::Winding, ts, None);
        }
    }

    pub fn stroke_path(&mut self, path: &Path, c: Rgba, width: f32) {
        self.stroke_path_ts(path, c, width, Transform::identity());
    }

    pub fn stroke_path_ts(&mut self, path: &Path, c: Rgba, width: f32, ts: Transform) {
        if let Some(mut pm) = self.pixmap() {
            pm.stroke_path(path, &paint(c), &stroke(width), ts, None);
        }
    }

    pub fn rounded_rect(&mut self, r: RectF, radius: f32, c: Rgba) {
        if let Some(p) = rounded_rect_path(r, radius) {
            self.fill_path(&p, c);
        }
    }

    pub fn rounded_rect_stroke(&mut self, r: RectF, radius: f32, width: f32, c: Rgba) {
        if let Some(p) = rounded_rect_path(r, radius) {
            self.stroke_path(&p, c, width);
        }
    }

    pub fn circle(&mut self, c: Pt, radius: f32, color: Rgba) {
        if let Some(p) = PathBuilder::from_circle(c.x, c.y, radius) {
            self.fill_path(&p, color);
        }
    }

    pub fn circle_stroke(&mut self, c: Pt, radius: f32, width: f32, color: Rgba) {
        if let Some(p) = PathBuilder::from_circle(c.x, c.y, radius) {
            self.stroke_path(&p, color, width);
        }
    }

    pub fn line(&mut self, a: Pt, b: Pt, width: f32, c: Rgba) {
        if let Some(p) = polyline_path(&[a, b], false) {
            self.stroke_path(&p, c, width);
        }
    }

    /// One line of text with its baseline at `baseline`. Returns the advance width.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, fonts: &Fonts, x: f32, baseline: f32, s: &str, px: f32, bold: bool, c: Rgba) -> f32 {
        let clip = self.bounds();
        fonts.draw(self.buf, self.w, self.h, clip, x, baseline, s, px, bold, c)
    }

    /// Text clipped to `clip`, for labels that must not spill out of their box.
    #[allow(clippy::too_many_arguments)]
    pub fn text_clipped(
        &mut self,
        fonts: &Fonts,
        clip: RectI,
        x: f32,
        baseline: f32,
        s: &str,
        px: f32,
        bold: bool,
        c: Rgba,
    ) -> f32 {
        fonts.draw(self.buf, self.w, self.h, clip, x, baseline, s, px, bold, c)
    }

    /// A small rounded label with text, anchored by its top-left corner. Returns its rectangle.
    #[allow(clippy::too_many_arguments)]
    pub fn label(&mut self, fonts: &Fonts, x: f32, y: f32, s: &str, px: f32, fg: Rgba, bg: Rgba) -> RectF {
        let lm = fonts.line_metrics(px, false);
        let pad_x = (px * 0.5).round();
        let pad_y = (px * 0.25).round();
        let w = fonts.measure(s, px, false).ceil() + pad_x * 2.0;
        let h = (lm.ascent + lm.descent).ceil() + pad_y * 2.0;
        let r = RectF::new(x.round(), y.round(), w, h);
        self.rounded_rect(r, px * 0.35, bg);
        self.text(fonts, r.x + pad_x, r.y + pad_y + lm.ascent, s, px, false, fg);
        r
    }
}

/// Size a [`Canvas::label`] would occupy, so callers can position it before drawing.
pub fn label_size(fonts: &Fonts, s: &str, px: f32) -> (f32, f32) {
    let lm = fonts.line_metrics(px, false);
    let pad_x = (px * 0.5).round();
    let pad_y = (px * 0.25).round();
    (fonts.measure(s, px, false).ceil() + pad_x * 2.0, (lm.ascent + lm.descent).ceil() + pad_y * 2.0)
}
