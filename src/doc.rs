//! The document: a base raster plus a stack of non-destructive annotation items.
//!
//! Nothing here mutates the captured pixels. Blur, pixelate, spotlight and crop are all items or
//! view state, so every edit can be undone and re-edited until the image is exported.

use crate::color::Rgba;
use crate::draw::{paint, polyline_path, Canvas};
use crate::font::Fonts;
use crate::geom::{Pt, RectF, RectI};
use crate::image::{blur_rect, darken_rect, pixelate_rect, Image};
use std::sync::Arc;
use tiny_skia::{LineCap, PathBuilder, Rect, Stroke, Transform};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub color: Rgba,
    /// Stroke width in image pixels. Other sizes (text, counters, blur strength) derive from it.
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Arrow { a: Pt, b: Pt },
    Line { a: Pt, b: Pt },
    Rect { r: RectF },
    Oval { r: RectF },
    Freehand { pts: Vec<Pt> },
    Highlight { a: Pt, b: Pt },
    Text { pos: Pt, text: String },
    Counter { c: Pt, n: u32 },
    Blur { r: RectF },
    Pixelate { r: RectF },
    Spotlight { r: RectF },
    Measure { a: Pt, b: Pt },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub shape: Shape,
    pub style: Style,
}

pub fn text_px(width: f32) -> f32 {
    12.0 + width * 3.0
}

pub fn counter_radius(width: f32) -> f32 {
    9.0 + width * 1.8
}

pub fn highlight_width(width: f32) -> f32 {
    10.0 + width * 2.5
}

fn blur_radius(width: f32) -> u32 {
    (3.0 + width * 1.5).round() as u32
}

fn pixel_block(width: f32) -> u32 {
    (4.0 + width * 2.0).round() as u32
}

/// How much of the original brightness survives outside a spotlight, out of 256.
const SPOTLIGHT_KEEP: u32 = 110;

impl Item {
    pub fn new(shape: Shape, style: Style) -> Self {
        Self { shape, style }
    }

    /// True for items that rewrite base pixels rather than draw on top of them.
    pub fn is_raster_effect(&self) -> bool {
        matches!(self.shape, Shape::Blur { .. } | Shape::Pixelate { .. } | Shape::Spotlight { .. })
    }

    fn text_size(&self, fonts: &Fonts) -> (f32, f32) {
        if let Shape::Text { text, .. } = &self.shape {
            let px = text_px(self.style.width);
            let lm = fonts.line_metrics(px, false);
            let mut w = px * 0.4;
            let mut lines = 0;
            for line in text.split('\n') {
                w = w.max(fonts.measure(line, px, false));
                lines += 1;
            }
            (w, lm.line_height * lines.max(1) as f32)
        } else {
            (0.0, 0.0)
        }
    }

    /// Bounding box in image space, including stroke thickness.
    pub fn bounds(&self, fonts: &Fonts) -> RectF {
        let w = self.style.width;
        match &self.shape {
            Shape::Arrow { a, b } => RectF::from_pts(*a, *b).inflate(w * 2.0 + 6.0),
            Shape::Line { a, b } => RectF::from_pts(*a, *b).inflate(w * 0.5 + 1.0),
            Shape::Measure { a, b } => RectF::from_pts(*a, *b).inflate(w + 24.0),
            Shape::Highlight { a, b } => RectF::from_pts(*a, *b).inflate(highlight_width(w) * 0.5),
            Shape::Rect { r } | Shape::Oval { r } => r.inflate(w * 0.5 + 1.0),
            Shape::Blur { r } | Shape::Pixelate { r } | Shape::Spotlight { r } => *r,
            Shape::Freehand { pts } => {
                let mut r = RectF::new(pts.first().map_or(0.0, |p| p.x), pts.first().map_or(0.0, |p| p.y), 0.0, 0.0);
                for p in pts {
                    r = r.union(&RectF::new(p.x, p.y, 0.0, 0.0));
                }
                r.inflate(w * 0.5 + 1.0)
            }
            Shape::Text { pos, .. } => {
                let (tw, th) = self.text_size(fonts);
                RectF::new(pos.x, pos.y, tw, th)
            }
            Shape::Counter { c, .. } => {
                let rad = counter_radius(w);
                RectF::new(c.x - rad, c.y - rad, rad * 2.0, rad * 2.0)
            }
        }
    }

    /// Whether a click at `p` (image space) should grab this item. `tol` is the slop in pixels.
    pub fn hit(&self, p: Pt, tol: f32, fonts: &Fonts) -> bool {
        let w = self.style.width;
        match &self.shape {
            Shape::Arrow { a, b } => p.dist_to_segment(*a, *b) <= w + tol,
            Shape::Line { a, b } | Shape::Measure { a, b } => p.dist_to_segment(*a, *b) <= w * 0.5 + tol,
            Shape::Highlight { a, b } => p.dist_to_segment(*a, *b) <= highlight_width(w) * 0.5 + tol,
            Shape::Rect { r } => {
                let outer = r.inflate(w * 0.5 + tol);
                let inner = r.inflate(-(w * 0.5 + tol));
                outer.contains(p) && !(inner.w > 0.0 && inner.h > 0.0 && inner.contains(p))
            }
            Shape::Oval { r } => {
                let (rx, ry) = (r.w * 0.5, r.h * 0.5);
                if rx < 1.0 || ry < 1.0 {
                    return r.inflate(tol).contains(p);
                }
                let c = r.center();
                let d = (((p.x - c.x) / rx).powi(2) + ((p.y - c.y) / ry).powi(2)).sqrt();
                (d - 1.0).abs() * rx.min(ry) <= w * 0.5 + tol
            }
            Shape::Freehand { pts } => {
                if pts.len() == 1 {
                    return p.dist(pts[0]) <= w * 0.5 + tol;
                }
                pts.windows(2).any(|s| p.dist_to_segment(s[0], s[1]) <= w * 0.5 + tol)
            }
            Shape::Blur { r } | Shape::Pixelate { r } | Shape::Spotlight { r } => r.contains(p),
            Shape::Text { .. } => self.bounds(fonts).inflate(tol).contains(p),
            Shape::Counter { c, .. } => p.dist(*c) <= counter_radius(w) + tol,
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match &mut self.shape {
            Shape::Arrow { a, b } | Shape::Line { a, b } | Shape::Highlight { a, b } | Shape::Measure { a, b } => {
                *a = a.offset(dx, dy);
                *b = b.offset(dx, dy);
            }
            Shape::Rect { r } | Shape::Oval { r } | Shape::Blur { r } | Shape::Pixelate { r } | Shape::Spotlight { r } => {
                *r = r.translate(dx, dy)
            }
            Shape::Freehand { pts } => {
                for p in pts.iter_mut() {
                    *p = p.offset(dx, dy);
                }
            }
            Shape::Text { pos, .. } => *pos = pos.offset(dx, dy),
            Shape::Counter { c, .. } => *c = c.offset(dx, dy),
        }
    }

    /// Grab points in image space. Two for segments, eight (clockwise from top-left) for boxes.
    pub fn handles(&self) -> Vec<Pt> {
        match &self.shape {
            Shape::Arrow { a, b } | Shape::Line { a, b } | Shape::Highlight { a, b } | Shape::Measure { a, b } => {
                vec![*a, *b]
            }
            Shape::Rect { r } | Shape::Oval { r } | Shape::Blur { r } | Shape::Pixelate { r } | Shape::Spotlight { r } => {
                let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
                let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
                vec![
                    Pt::new(x0, y0),
                    Pt::new(cx, y0),
                    Pt::new(x1, y0),
                    Pt::new(x1, cy),
                    Pt::new(x1, y1),
                    Pt::new(cx, y1),
                    Pt::new(x0, y1),
                    Pt::new(x0, cy),
                ]
            }
            _ => Vec::new(),
        }
    }

    /// Move handle `idx` to `p`. `start` is the shape as it was when the drag began, which keeps
    /// the opposite edge anchored even if the box is dragged inside out.
    pub fn drag_handle(&mut self, idx: usize, p: Pt, start: &Shape) {
        match (&mut self.shape, start) {
            (Shape::Arrow { a, b }, _)
            | (Shape::Line { a, b }, _)
            | (Shape::Highlight { a, b }, _)
            | (Shape::Measure { a, b }, _) => {
                if idx == 0 {
                    *a = p;
                } else {
                    *b = p;
                }
            }
            (Shape::Rect { r }, Shape::Rect { r: s })
            | (Shape::Oval { r }, Shape::Oval { r: s })
            | (Shape::Blur { r }, Shape::Blur { r: s })
            | (Shape::Pixelate { r }, Shape::Pixelate { r: s })
            | (Shape::Spotlight { r }, Shape::Spotlight { r: s }) => {
                let (mut x0, mut x1) = (s.x, s.right());
                let (mut y0, mut y1) = (s.y, s.bottom());
                match idx {
                    0 | 6 | 7 => x0 = p.x,
                    2 | 3 | 4 => x1 = p.x,
                    _ => {}
                }
                match idx {
                    0 | 1 | 2 => y0 = p.y,
                    4 | 5 | 6 => y1 = p.y,
                    _ => {}
                }
                *r = RectF::from_pts(Pt::new(x0, y0), Pt::new(x1, y1));
            }
            _ => {}
        }
    }

    /// True if the item is too small to be worth keeping (e.g. a click without a drag).
    pub fn is_degenerate(&self) -> bool {
        match &self.shape {
            Shape::Arrow { a, b } | Shape::Line { a, b } | Shape::Highlight { a, b } | Shape::Measure { a, b } => {
                a.dist(*b) < 3.0
            }
            Shape::Rect { r } | Shape::Oval { r } | Shape::Blur { r } | Shape::Pixelate { r } | Shape::Spotlight { r } => {
                r.w < 3.0 || r.h < 3.0
            }
            Shape::Freehand { pts } => pts.is_empty(),
            Shape::Text { text, .. } => text.trim().is_empty(),
            Shape::Counter { .. } => false,
        }
    }
}

#[derive(Clone)]
pub struct Doc {
    pub base: Arc<Image>,
    pub items: Vec<Item>,
    /// Visible region in base-image pixels. `None` shows the whole image.
    pub crop: Option<RectI>,
}

impl Doc {
    pub fn new(base: Image) -> Self {
        Self { base: Arc::new(base), items: Vec::new(), crop: None }
    }

    pub fn crop_rect(&self) -> RectI {
        match self.crop {
            Some(c) => c.intersect(&self.base.rect()),
            None => self.base.rect(),
        }
    }

    /// The whole base image with every item rendered onto it (crop not applied).
    pub fn flatten(&self, fonts: &Fonts) -> Image {
        let mut img = (*self.base).clone();
        render_items(&mut img, &self.items, fonts);
        img
    }

    /// What the user gets when they copy or save: flattened and cropped.
    pub fn export(&self, fonts: &Fonts) -> Image {
        let flat = self.flatten(fonts);
        match self.crop {
            Some(_) => flat.crop(self.crop_rect()),
            None => flat,
        }
    }
}

/// Render `items` onto `img`. Raster effects go first so that vector annotations drawn over a
/// blurred or dimmed area stay sharp.
pub fn render_items(img: &mut Image, items: &[Item], fonts: &Fonts) {
    for it in items {
        match &it.shape {
            Shape::Blur { r } => blur_rect(img, r.round(), blur_radius(it.style.width)),
            Shape::Pixelate { r } => pixelate_rect(img, r.round(), pixel_block(it.style.width)),
            _ => {}
        }
    }
    let lit: Vec<RectI> = items
        .iter()
        .filter_map(|it| match &it.shape {
            Shape::Spotlight { r } => Some(r.round().intersect(&img.rect())),
            _ => None,
        })
        .filter(|r| !r.is_empty())
        .collect();
    if !lit.is_empty() {
        apply_spotlight(img, &lit);
    }
    let (w, h) = (img.w as i32, img.h as i32);
    let mut cv = Canvas::new(&mut img.data, w, h);
    for it in items {
        if !it.is_raster_effect() {
            draw_item(&mut cv, it, fonts);
        }
    }
}

/// Darken everything outside the union of `lit`.
fn apply_spotlight(img: &mut Image, lit: &[RectI]) {
    let w = img.w as i32;
    for y in 0..img.h as i32 {
        // Collect the lit x-ranges on this row, then darken the gaps between them.
        let mut spans: Vec<(i32, i32)> =
            lit.iter().filter(|r| y >= r.y && y < r.bottom()).map(|r| (r.x, r.right())).collect();
        spans.sort_unstable();
        let mut x = 0;
        for (a, b) in spans {
            if a > x {
                darken_rect(img, RectI::new(x, y, a - x, 1), SPOTLIGHT_KEEP);
            }
            x = x.max(b);
        }
        if x < w {
            darken_rect(img, RectI::new(x, y, w - x, 1), SPOTLIGHT_KEEP);
        }
    }
}

/// Outline of a tapered arrow from `a` (tail) to `b` (tip).
pub fn arrow_polygon(a: Pt, b: Pt, width: f32) -> Vec<Pt> {
    let len = a.dist(b).max(0.001);
    let d = Pt::new((b.x - a.x) / len, (b.y - a.y) / len);
    let n = Pt::new(-d.y, d.x);
    let head_len = (width * 3.5 + 8.0).min(len * 0.7);
    let head_half = head_len * 0.5;
    // The shaft meets the head a little inside its base, which gives the barbs a swept look.
    let neck = len - head_len * 0.82;
    let shaft_half = (width * 0.5).min(head_half * 0.6);
    let tail_half = (width * 0.2).max(0.6).min(shaft_half);
    let at = |t: f32, off: f32| Pt::new(a.x + d.x * t + n.x * off, a.y + d.y * t + n.y * off);
    vec![
        at(0.0, tail_half),
        at(neck, shaft_half),
        at(len - head_len, head_half),
        b,
        at(len - head_len, -head_half),
        at(neck, -shaft_half),
        at(0.0, -tail_half),
    ]
}

fn smooth_path(pts: &[Pt]) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    let first = pts.first()?;
    pb.move_to(first.x, first.y);
    if pts.len() == 2 {
        pb.line_to(pts[1].x, pts[1].y);
    } else {
        // Run quadratic curves through the midpoints so hand-drawn strokes lose their corners.
        for i in 1..pts.len() - 1 {
            let mid = pts[i].lerp(pts[i + 1], 0.5);
            pb.quad_to(pts[i].x, pts[i].y, mid.x, mid.y);
        }
        let last = pts[pts.len() - 1];
        pb.line_to(last.x, last.y);
    }
    pb.finish()
}

/// Text shown on a measurement: the length, or width x height for a diagonal.
pub fn measure_label(a: Pt, b: Pt) -> String {
    let (dx, dy) = ((b.x - a.x).abs().round() as i32, (b.y - a.y).abs().round() as i32);
    if dx == 0 || dy == 0 {
        format!("{}", dx.max(dy))
    } else {
        format!("{} × {}", dx, dy)
    }
}

pub fn draw_item(cv: &mut Canvas, it: &Item, fonts: &Fonts) {
    let Style { color, width } = it.style;
    match &it.shape {
        Shape::Arrow { a, b } => {
            if let Some(p) = polyline_path(&arrow_polygon(*a, *b, width), true) {
                cv.fill_path(&p, color);
            }
        }
        Shape::Line { a, b } => cv.line(*a, *b, width, color),
        Shape::Rect { r } => cv.rounded_rect_stroke(*r, width.min(r.w.min(r.h) * 0.25), width, color),
        Shape::Oval { r } => {
            if let Some(p) = Rect::from_xywh(r.x, r.y, r.w, r.h).and_then(PathBuilder::from_oval) {
                cv.stroke_path(&p, color, width);
            }
        }
        Shape::Freehand { pts } => {
            if pts.len() == 1 {
                cv.circle(pts[0], width * 0.5, color);
            } else if let Some(p) = smooth_path(pts) {
                cv.stroke_path(&p, color, width);
            }
        }
        Shape::Highlight { a, b } => {
            if let (Some(p), Some(mut pm)) = (polyline_path(&[*a, *b], false), cv.pixmap()) {
                let st = Stroke { width: highlight_width(width), line_cap: LineCap::Butt, ..Stroke::default() };
                pm.stroke_path(&p, &paint(color.with_alpha(105)), &st, Transform::identity(), None);
            }
        }
        Shape::Text { pos, text } => {
            let px = text_px(width);
            let lm = fonts.line_metrics(px, false);
            for (i, line) in text.split('\n').enumerate() {
                let baseline = pos.y + lm.ascent + lm.line_height * i as f32;
                cv.text(fonts, pos.x, baseline, line, px, false, color);
            }
        }
        Shape::Counter { c, n } => {
            let rad = counter_radius(width);
            cv.circle(*c, rad, color);
            let s = n.to_string();
            let px = rad * if s.len() > 1 { 1.0 } else { 1.2 };
            let lm = fonts.line_metrics(px, true);
            let tw = fonts.measure(&s, px, true);
            // Digits have no descender, so centre on the cap height rather than the line box.
            cv.text(fonts, c.x - tw * 0.5, c.y + lm.ascent * 0.36, &s, px, true, color.readable_on());
        }
        Shape::Measure { a, b } => {
            let len = a.dist(*b).max(0.001);
            let n = Pt::new(-(b.y - a.y) / len, (b.x - a.x) / len);
            let lw = (width * 0.5).max(1.0);
            let tick = 5.0 + width;
            cv.line(*a, *b, lw, color);
            for p in [*a, *b] {
                cv.line(p.offset(n.x * tick, n.y * tick), p.offset(-n.x * tick, -n.y * tick), lw, color);
            }
            let px = 10.0 + width * 1.5;
            let s = measure_label(*a, *b);
            let (tw, th) = crate::draw::label_size(fonts, &s, px);
            let mid = a.lerp(*b, 0.5);
            // Sit the label beside the line, on whichever side the normal points.
            let off = tick + 4.0 + if n.x.abs() > n.y.abs() { tw * 0.5 } else { th * 0.5 };
            let (lx, ly) = (mid.x + n.x * off - tw * 0.5, mid.y + n.y * off - th * 0.5);
            cv.label(fonts, lx, ly, &s, px, color.readable_on(), color);
        }
        Shape::Blur { .. } | Shape::Pixelate { .. } | Shape::Spotlight { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> Style {
        Style { color: Rgba::rgb(255, 0, 0), width: 4.0 }
    }

    fn fonts() -> Option<Fonts> {
        Fonts::load_system()
    }

    #[test]
    fn flatten_leaves_base_untouched_and_draws_items() {
        let Some(f) = fonts() else { return };
        let mut doc = Doc::new(Image::filled(100, 60, Rgba::WHITE));
        doc.items.push(Item::new(Shape::Line { a: Pt::new(10.0, 30.0), b: Pt::new(90.0, 30.0) }, style()));
        let flat = doc.flatten(&f);
        assert_eq!(doc.base.pixel(50, 30), Some(Rgba::WHITE));
        assert_eq!(flat.pixel(50, 30), Some(Rgba::rgb(255, 0, 0)));
        assert_eq!(flat.pixel(50, 5), Some(Rgba::WHITE));
    }

    #[test]
    fn export_applies_crop() {
        let Some(f) = fonts() else { return };
        let mut doc = Doc::new(Image::filled(100, 60, Rgba::WHITE));
        doc.crop = Some(RectI::new(10, 10, 30, 20));
        let out = doc.export(&f);
        assert_eq!((out.w, out.h), (30, 20));
    }

    #[test]
    fn spotlight_darkens_outside_only() {
        let Some(f) = fonts() else { return };
        let mut doc = Doc::new(Image::filled(40, 40, Rgba::WHITE));
        doc.items.push(Item::new(Shape::Spotlight { r: RectF::new(10.0, 10.0, 10.0, 10.0) }, style()));
        let flat = doc.flatten(&f);
        assert_eq!(flat.pixel(15, 15), Some(Rgba::WHITE));
        assert!(flat.pixel(2, 2).unwrap().r < 140);
        assert!(flat.pixel(30, 15).unwrap().r < 140);
    }

    #[test]
    fn rect_hit_is_border_only() {
        let Some(f) = fonts() else { return };
        let it = Item::new(Shape::Rect { r: RectF::new(10.0, 10.0, 100.0, 80.0) }, style());
        assert!(it.hit(Pt::new(10.0, 50.0), 3.0, &f));
        assert!(!it.hit(Pt::new(60.0, 50.0), 3.0, &f));
    }

    #[test]
    fn dragging_a_corner_past_its_opposite_keeps_the_rect_normalised() {
        let start = Shape::Rect { r: RectF::new(10.0, 10.0, 20.0, 20.0) };
        let mut it = Item::new(start.clone(), style());
        it.drag_handle(0, Pt::new(50.0, 60.0), &start);
        assert_eq!(it.shape, Shape::Rect { r: RectF::new(30.0, 30.0, 20.0, 30.0) });
    }

    #[test]
    fn edge_handles_move_one_axis() {
        let start = Shape::Rect { r: RectF::new(10.0, 10.0, 20.0, 20.0) };
        let mut it = Item::new(start.clone(), style());
        it.drag_handle(3, Pt::new(50.0, 99.0), &start);
        assert_eq!(it.shape, Shape::Rect { r: RectF::new(10.0, 10.0, 40.0, 20.0) });
    }

    #[test]
    fn measure_label_formats() {
        assert_eq!(measure_label(Pt::new(0.0, 5.0), Pt::new(120.0, 5.0)), "120");
        assert_eq!(measure_label(Pt::new(0.0, 0.0), Pt::new(30.0, 40.0)), "30 × 40");
    }
}
