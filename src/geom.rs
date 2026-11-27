//! Small geometry helpers shared by the document model and the UI.

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn dist(self, o: Pt) -> f32 {
        ((self.x - o.x).powi(2) + (self.y - o.y).powi(2)).sqrt()
    }

    pub fn offset(self, dx: f32, dy: f32) -> Pt {
        Pt::new(self.x + dx, self.y + dy)
    }

    pub fn lerp(self, o: Pt, t: f32) -> Pt {
        Pt::new(self.x + (o.x - self.x) * t, self.y + (o.y - self.y) * t)
    }

    /// Distance from this point to the segment `a`-`b`.
    pub fn dist_to_segment(self, a: Pt, b: Pt) -> f32 {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len2 = dx * dx + dy * dy;
        if len2 <= f32::EPSILON {
            return self.dist(a);
        }
        let t = (((self.x - a.x) * dx + (self.y - a.y) * dy) / len2).clamp(0.0, 1.0);
        self.dist(Pt::new(a.x + dx * t, a.y + dy * t))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Normalised rectangle spanning two arbitrary corners.
    pub fn from_pts(a: Pt, b: Pt) -> Self {
        let (x0, x1) = if a.x <= b.x { (a.x, b.x) } else { (b.x, a.x) };
        let (y0, y1) = if a.y <= b.y { (a.y, b.y) } else { (b.y, a.y) };
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center(&self) -> Pt {
        Pt::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    pub fn contains(&self, p: Pt) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.right() && p.y < self.bottom()
    }

    pub fn inflate(&self, d: f32) -> RectF {
        RectF::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }

    pub fn translate(&self, dx: f32, dy: f32) -> RectF {
        RectF::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    pub fn union(&self, o: &RectF) -> RectF {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = self.right().max(o.right());
        let y1 = self.bottom().max(o.bottom());
        RectF::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Smallest integer rectangle that fully covers this one.
    pub fn to_i(&self) -> RectI {
        let x0 = self.x.floor() as i32;
        let y0 = self.y.floor() as i32;
        let x1 = self.right().ceil() as i32;
        let y1 = self.bottom().ceil() as i32;
        RectI::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Nearest integer rectangle (edges rounded), used for pixel-snapped regions.
    pub fn round(&self) -> RectI {
        let x0 = self.x.round() as i32;
        let y0 = self.y.round() as i32;
        let x1 = self.right().round() as i32;
        let y1 = self.bottom().round() as i32;
        RectI::new(x0, y0, x1 - x0, y1 - y0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// Normalised rectangle from two corners; both corner pixels are included.
    pub fn from_corners_inclusive(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        let (l, r) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
        let (t, b) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
        Self::new(l, t, r - l + 1, b - t + 1)
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn intersect(&self, o: &RectI) -> RectI {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        if x1 <= x0 || y1 <= y0 {
            RectI::new(x0, y0, 0, 0)
        } else {
            RectI::new(x0, y0, x1 - x0, y1 - y0)
        }
    }

    pub fn union(&self, o: &RectI) -> RectI {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = self.right().max(o.right());
        let y1 = self.bottom().max(o.bottom());
        RectI::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn inflate(&self, d: i32) -> RectI {
        RectI::new(self.x - d, self.y - d, self.w + 2 * d, self.h + 2 * d)
    }

    pub fn translate(&self, dx: i32, dy: i32) -> RectI {
        RectI::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    pub fn to_f(&self) -> RectF {
        RectF::new(self.x as f32, self.y as f32, self.w as f32, self.h as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_from_points_is_normalised() {
        let r = RectF::from_pts(Pt::new(10.0, 2.0), Pt::new(4.0, 8.0));
        assert_eq!(r, RectF::new(4.0, 2.0, 6.0, 6.0));
    }

    #[test]
    fn intersect_of_disjoint_rects_is_empty() {
        let a = RectI::new(0, 0, 10, 10);
        assert!(a.intersect(&RectI::new(10, 0, 5, 5)).is_empty());
        assert_eq!(a.intersect(&RectI::new(5, 5, 10, 10)), RectI::new(5, 5, 5, 5));
    }

    #[test]
    fn inclusive_corners_cover_both_pixels() {
        assert_eq!(RectI::from_corners_inclusive(5, 5, 5, 5), RectI::new(5, 5, 1, 1));
        assert_eq!(RectI::from_corners_inclusive(9, 3, 4, 7), RectI::new(4, 3, 6, 5));
    }

    #[test]
    fn segment_distance() {
        let p = Pt::new(5.0, 3.0);
        assert!((p.dist_to_segment(Pt::new(0.0, 0.0), Pt::new(10.0, 0.0)) - 3.0).abs() < 1e-4);
        assert!((p.dist_to_segment(Pt::new(8.0, 3.0), Pt::new(20.0, 3.0)) - 3.0).abs() < 1e-4);
    }
}
