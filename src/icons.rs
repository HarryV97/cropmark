//! Toolbar icons, drawn as vector paths at whatever size the DPI calls for.
//! Every icon is designed on a 24 x 24 grid.

use crate::color::Rgba;
use crate::draw::{paint, stroke, Canvas};
use crate::geom::{Pt, RectF};
use tiny_skia::{FillRule, PathBuilder, Rect, Transform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Select,
    Arrow,
    Line,
    Rect,
    Oval,
    Pen,
    Highlight,
    Text,
    Counter,
    Blur,
    Pixelate,
    Spotlight,
    Measure,
    Undo,
    Redo,
    Pin,
    Copy,
    Save,
    Ocr,
}

/// Draw `icon` centred in `r`.
pub fn draw_icon(cv: &mut Canvas, icon: Icon, r: RectF, color: Rgba) {
    let size = r.w.min(r.h);
    let s = size / 24.0;
    let ts = Transform::from_scale(s, s).post_translate(r.x + (r.w - size) * 0.5, r.y + (r.h - size) * 0.5);
    let Some(mut pm) = cv.pixmap() else { return };
    let p = paint(color);
    let st = stroke(1.7);

    let mut stroked = PathBuilder::new();
    let mut filled = PathBuilder::new();
    match icon {
        Icon::Select => {
            stroked.move_to(6.0, 3.5);
            stroked.line_to(6.0, 19.0);
            stroked.line_to(10.2, 15.2);
            stroked.line_to(13.0, 21.0);
            stroked.line_to(15.4, 19.9);
            stroked.line_to(12.7, 14.2);
            stroked.line_to(18.2, 14.2);
            stroked.close();
        }
        Icon::Arrow => {
            stroked.move_to(5.0, 19.0);
            stroked.line_to(18.5, 5.5);
            stroked.move_to(10.0, 5.0);
            stroked.line_to(19.0, 5.0);
            stroked.line_to(19.0, 14.0);
        }
        Icon::Line => {
            stroked.move_to(5.0, 19.0);
            stroked.line_to(19.0, 5.0);
        }
        Icon::Rect => {
            if let Some(path) = crate::draw::rounded_rect_path(RectF::new(4.0, 6.0, 16.0, 12.0), 2.0) {
                stroked.push_path(&path);
            }
        }
        Icon::Oval => {
            if let Some(o) = Rect::from_xywh(3.5, 5.5, 17.0, 13.0) {
                stroked.push_oval(o);
            }
        }
        Icon::Pen => {
            stroked.move_to(4.0, 17.0);
            stroked.cubic_to(7.5, 6.0, 10.0, 21.0, 13.0, 12.0);
            stroked.cubic_to(15.0, 6.0, 18.0, 10.5, 20.0, 7.0);
        }
        Icon::Highlight => {
            // A marker nib resting on the stroke it just made.
            stroked.move_to(9.0, 14.5);
            stroked.line_to(15.5, 5.0);
            stroked.line_to(19.0, 7.5);
            stroked.line_to(12.5, 17.0);
            stroked.close();
            stroked.move_to(9.0, 14.5);
            stroked.line_to(7.5, 18.5);
            stroked.line_to(12.5, 17.0);
            filled.push_rect(Rect::from_xywh(4.0, 19.5, 16.0, 2.2).unwrap());
        }
        Icon::Text => {
            stroked.move_to(6.0, 8.0);
            stroked.line_to(6.0, 5.5);
            stroked.line_to(18.0, 5.5);
            stroked.line_to(18.0, 8.0);
            stroked.move_to(12.0, 5.5);
            stroked.line_to(12.0, 19.0);
            stroked.move_to(9.5, 19.0);
            stroked.line_to(14.5, 19.0);
        }
        Icon::Counter => {
            stroked.push_circle(12.0, 12.0, 8.5);
            stroked.move_to(10.3, 9.8);
            stroked.line_to(12.6, 8.0);
            stroked.line_to(12.6, 16.2);
        }
        Icon::Blur => {
            stroked.move_to(12.0, 3.5);
            stroked.cubic_to(9.0, 7.5, 6.0, 11.0, 6.0, 14.5);
            stroked.cubic_to(6.0, 18.0, 8.7, 20.5, 12.0, 20.5);
            stroked.cubic_to(15.3, 20.5, 18.0, 18.0, 18.0, 14.5);
            stroked.cubic_to(18.0, 11.0, 15.0, 7.5, 12.0, 3.5);
            stroked.close();
        }
        Icon::Pixelate => {
            for (x, y) in [(4.0, 4.0), (14.6, 4.0), (9.3, 9.3), (4.0, 14.6), (14.6, 14.6)] {
                filled.push_rect(Rect::from_xywh(x, y, 5.4, 5.4).unwrap());
            }
        }
        Icon::Spotlight => {
            if let Some(path) = crate::draw::rounded_rect_path(RectF::new(3.5, 5.0, 17.0, 14.0), 2.0) {
                stroked.push_path(&path);
            }
            filled.push_rect(Rect::from_xywh(8.0, 9.0, 8.0, 6.0).unwrap());
        }
        Icon::Measure => {
            if let Some(path) = crate::draw::rounded_rect_path(RectF::new(2.5, 8.0, 19.0, 8.0), 1.5) {
                stroked.push_path(&path);
            }
            for (x, len) in [(6.5, 3.0), (10.2, 4.2), (13.8, 3.0), (17.5, 4.2)] {
                stroked.move_to(x, 8.0);
                stroked.line_to(x, 8.0 + len);
            }
        }
        Icon::Undo | Icon::Redo => {
            stroked.move_to(8.5, 5.0);
            stroked.line_to(4.5, 9.0);
            stroked.line_to(8.5, 13.0);
            stroked.move_to(4.5, 9.0);
            stroked.line_to(14.0, 9.0);
            stroked.cubic_to(17.5, 9.0, 19.8, 11.3, 19.8, 14.0);
            stroked.cubic_to(19.8, 16.7, 17.5, 19.0, 14.0, 19.0);
            stroked.line_to(9.5, 19.0);
        }
        Icon::Pin => {
            // Pushpin seen from the side: cap, body, flared collar, needle.
            stroked.move_to(8.5, 4.0);
            stroked.line_to(15.5, 4.0);
            stroked.move_to(9.8, 4.0);
            stroked.line_to(9.8, 10.2);
            stroked.line_to(7.0, 14.0);
            stroked.line_to(17.0, 14.0);
            stroked.line_to(14.2, 10.2);
            stroked.line_to(14.2, 4.0);
            stroked.move_to(12.0, 14.0);
            stroked.line_to(12.0, 20.5);
        }
        Icon::Copy => {
            if let Some(path) = crate::draw::rounded_rect_path(RectF::new(8.5, 8.5, 11.5, 11.5), 2.0) {
                stroked.push_path(&path);
            }
            stroked.move_to(5.5, 15.0);
            stroked.cubic_to(4.6, 15.0, 4.0, 14.4, 4.0, 13.5);
            stroked.line_to(4.0, 5.5);
            stroked.cubic_to(4.0, 4.6, 4.6, 4.0, 5.5, 4.0);
            stroked.line_to(13.5, 4.0);
            stroked.cubic_to(14.4, 4.0, 15.0, 4.6, 15.0, 5.5);
        }
        Icon::Ocr => {
            // Scan-frame corners around three lines of text.
            for (cx, cy, dx, dy) in [(4.0, 4.5, 1.0, 1.0), (20.0, 4.5, -1.0, 1.0), (4.0, 19.5, 1.0, -1.0), (20.0, 19.5, -1.0, -1.0)] {
                stroked.move_to(cx + dx * 4.0, cy);
                stroked.line_to(cx, cy);
                stroked.line_to(cx, cy + dy * 4.0);
            }
            for (y, x1) in [(9.0, 16.0), (12.0, 14.0), (15.0, 16.0)] {
                stroked.move_to(8.0, y);
                stroked.line_to(x1, y);
            }
        }
        Icon::Save => {
            stroked.move_to(12.0, 4.0);
            stroked.line_to(12.0, 15.0);
            stroked.move_to(7.5, 10.5);
            stroked.line_to(12.0, 15.0);
            stroked.line_to(16.5, 10.5);
            stroked.move_to(5.0, 19.5);
            stroked.line_to(19.0, 19.5);
        }
    }

    // Redo is undo mirrored about the vertical centre line.
    let ts = if icon == Icon::Redo { Transform::from_scale(-1.0, 1.0).post_translate(24.0, 0.0).post_concat(ts) } else { ts };
    if let Some(path) = stroked.finish() {
        pm.stroke_path(&path, &p, &st, ts, None);
    }
    if let Some(path) = filled.finish() {
        pm.fill_path(&path, &p, FillRule::Winding, ts, None);
    }
}

/// The application icon: four viewfinder corners around a centre dot on a rounded blue tile.
/// Fills the whole `size` x `size` canvas, which should start out transparent.
pub fn draw_app_icon(cv: &mut Canvas, size: i32) {
    let s = size as f32;
    cv.rounded_rect(RectF::new(0.0, 0.0, s, s), s * 0.22, Rgba::rgb(0x2F, 0x7C, 0xF6));
    let (m, l, w) = (s * 0.25, s * 0.19, (s * 0.09).max(1.3));
    for (cx, cy, dx, dy) in [(m, m, 1.0, 1.0), (s - m, m, -1.0, 1.0), (m, s - m, 1.0, -1.0), (s - m, s - m, -1.0, -1.0)] {
        let pts = [Pt::new(cx + dx * l, cy), Pt::new(cx, cy), Pt::new(cx, cy + dy * l)];
        if let Some(p) = crate::draw::polyline_path(&pts, false) {
            cv.stroke_path(&p, Rgba::WHITE, w);
        }
    }
    cv.circle(Pt::new(s * 0.5, s * 0.5), s * 0.09, Rgba::WHITE);
}
