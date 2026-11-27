//! Area-selection overlay: a frozen copy of the screen with a crosshair, a magnifier and a
//! drag-to-select rectangle.
//!
//! The overlay covers every monitor, so repainting it whole on each mouse move would mean
//! pushing tens of megabytes per frame. Instead [`Overlay::render`] repaints only what changed
//! and returns those rectangles for the shell to present.

use crate::color::Rgba;
use crate::draw::{label_size, Canvas};
use crate::font::Fonts;
use crate::geom::RectI;
use crate::image::{blit_scaled, Image};
use crate::input::{Button, Event, Key, Mods};
use std::rc::Rc;

/// Source pixels shown across the magnifier (odd, so one pixel sits dead centre).
const LENS_PIXELS: i32 = 13;
/// Smallest selection that counts as deliberate rather than a stray click.
const MIN_SELECTION: i32 = 3;

/// What the selection will be used for. It only changes the on-screen hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Picture,
    Text,
    Scroll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayAction {
    None,
    Cancel,
    /// The chosen region, in screenshot coordinates.
    Select(RectI),
    /// Move the real mouse cursor by this many pixels (arrow-key nudging).
    MoveCursor(i32, i32),
}

pub struct Overlay {
    fonts: Rc<Fonts>,
    shot: Image,
    monitors: Vec<RectI>,
    windows: Vec<RectI>,
    scale: f32,
    mouse: (i32, i32),
    anchor: Option<(i32, i32)>,
    sel: Option<RectI>,
    moving: bool,
    window_mode: bool,
    purpose: Purpose,
    lens: bool,
    first: bool,
    prev_sel: Option<RectI>,
    prev_decor: Vec<RectI>,
}

impl Overlay {
    /// `monitors` and `windows` are in screenshot coordinates; `windows` is topmost first.
    pub fn new(shot: Image, monitors: Vec<RectI>, windows: Vec<RectI>, fonts: Rc<Fonts>, scale: f32, lens: bool) -> Self {
        Self {
            fonts,
            shot,
            monitors,
            windows,
            scale,
            mouse: (-1, -1),
            anchor: None,
            sel: None,
            moving: false,
            window_mode: false,
            purpose: Purpose::Picture,
            lens,
            first: true,
            prev_sel: None,
            prev_decor: Vec::new(),
        }
    }

    pub fn shot(&self) -> &Image {
        &self.shot
    }

    pub fn into_shot(self) -> Image {
        self.shot
    }

    pub fn selection(&self) -> Option<RectI> {
        self.sel
    }

    pub fn set_purpose(&mut self, purpose: Purpose) {
        self.purpose = purpose;
    }

    pub fn set_mouse(&mut self, x: i32, y: i32) {
        self.mouse = (x, y);
    }

    fn bounds(&self) -> RectI {
        self.shot.rect()
    }

    fn monitor_at(&self, x: i32, y: i32) -> RectI {
        self.monitors.iter().copied().find(|m| m.contains(x, y)).unwrap_or_else(|| self.bounds())
    }

    fn window_at(&self, x: i32, y: i32) -> Option<RectI> {
        self.windows.iter().map(|w| w.intersect(&self.bounds())).find(|w| w.contains(x, y))
    }

    pub fn handle(&mut self, ev: Event, mods: Mods) -> OverlayAction {
        match ev {
            Event::MouseMove { x, y } => {
                let (x, y) = (x as i32, y as i32);
                let (dx, dy) = (x - self.mouse.0, y - self.mouse.1);
                self.mouse = (x, y);
                if self.window_mode {
                    self.sel = self.window_at(x, y);
                } else if let Some(a) = self.anchor {
                    if self.moving {
                        // Space held: slide the whole rectangle instead of resizing it.
                        self.anchor = Some((a.0 + dx, a.1 + dy));
                    }
                    self.update_selection(mods);
                }
            }
            Event::MouseDown { button: Button::Left, x, y } => {
                self.mouse = (x as i32, y as i32);
                if !self.window_mode {
                    self.anchor = Some(self.mouse);
                    self.sel = None;
                }
            }
            Event::MouseUp { button: Button::Left, .. } => {
                if self.window_mode {
                    if let Some(w) = self.sel {
                        return OverlayAction::Select(w);
                    }
                } else if self.anchor.take().is_some() {
                    self.moving = false;
                    match self.sel {
                        Some(r) if r.w >= MIN_SELECTION && r.h >= MIN_SELECTION => return OverlayAction::Select(r),
                        _ => self.sel = None,
                    }
                }
            }
            Event::MouseDown { button: Button::Right, .. } => return OverlayAction::Cancel,
            Event::KeyDown(key) => match key {
                Key::Escape => return OverlayAction::Cancel,
                Key::Enter => {
                    // Enter confirms the current rectangle, or grabs the whole monitor if none.
                    let r = self.sel.unwrap_or_else(|| self.monitor_at(self.mouse.0, self.mouse.1));
                    return OverlayAction::Select(r.intersect(&self.bounds()));
                }
                Key::Space => {
                    if self.anchor.is_some() {
                        self.moving = true;
                    } else {
                        self.window_mode = !self.window_mode;
                        self.sel = if self.window_mode { self.window_at(self.mouse.0, self.mouse.1) } else { None };
                    }
                }
                Key::Char('L') => self.lens = !self.lens,
                Key::Left | Key::Right | Key::Up | Key::Down => {
                    let step = if mods.shift { 10 } else { 1 };
                    return match key {
                        Key::Left => OverlayAction::MoveCursor(-step, 0),
                        Key::Right => OverlayAction::MoveCursor(step, 0),
                        Key::Up => OverlayAction::MoveCursor(0, -step),
                        _ => OverlayAction::MoveCursor(0, step),
                    };
                }
                _ => {}
            },
            Event::KeyUp(Key::Space) => self.moving = false,
            _ => {}
        }
        OverlayAction::None
    }

    fn update_selection(&mut self, mods: Mods) {
        let Some((ax, ay)) = self.anchor else { return };
        let b = self.bounds();
        let (mut mx, mut my) = (self.mouse.0.clamp(b.x, b.right()), self.mouse.1.clamp(b.y, b.bottom()));
        if mods.shift && !self.moving {
            let side = (mx - ax).abs().max((my - ay).abs());
            mx = ax + side * (mx - ax).signum();
            my = ay + side * (my - ay).signum();
        }
        let (x0, x1) = (ax.min(mx), ax.max(mx));
        let (y0, y1) = (ay.min(my), ay.max(my));
        let r = RectI::new(x0, y0, x1 - x0, y1 - y0).intersect(&b);
        self.sel = if r.is_empty() { None } else { Some(r) };
    }

    // ---- painting -------------------------------------------------------------------------

    fn lens_rects(&self) -> Option<(RectI, RectI)> {
        if !self.lens || self.window_mode {
            return None;
        }
        let s = self.scale;
        let cell = (9.0 * s).round().max(4.0) as i32;
        let size = LENS_PIXELS * cell;
        let label_h = (24.0 * s).round() as i32;
        let pad = (3.0 * s).round().max(2.0) as i32;
        let (ow, oh) = (size + pad * 2, size + pad * 2 + label_h);
        let off = (22.0 * s).round() as i32;
        let mon = self.monitor_at(self.mouse.0, self.mouse.1);
        let mut x = self.mouse.0 + off;
        let mut y = self.mouse.1 + off;
        if x + ow > mon.right() {
            x = self.mouse.0 - off - ow;
        }
        if y + oh > mon.bottom() {
            y = self.mouse.1 - off - oh;
        }
        let outer = RectI::new(x.max(mon.x), y.max(mon.y), ow, oh);
        let lens = RectI::new(outer.x + pad, outer.y + pad, size, size);
        Some((outer, lens))
    }

    fn size_label(&self) -> Option<(String, RectI)> {
        let sel = self.sel?;
        let s = self.scale;
        let text = format!("{} × {}", sel.w, sel.h);
        let (w, h) = label_size(&self.fonts, &text, 12.0 * s);
        let gap = (6.0 * s).round() as i32;
        let b = self.bounds();
        let mut y = sel.y - h as i32 - gap;
        if y < self.monitor_at(sel.x, sel.y).y {
            y = sel.y + gap;
        }
        let x = sel.x.clamp(b.x, (b.right() - w as i32).max(b.x));
        Some((text, RectI::new(x, y, w.ceil() as i32, h.ceil() as i32)))
    }

    fn hint(&self) -> Option<(&'static str, RectI)> {
        if self.anchor.is_some() || (self.sel.is_some() && !self.window_mode) {
            return None;
        }
        let text = if self.purpose == Purpose::Text {
            "Drag over the text you want to copy   ·   Esc: cancel"
        } else if self.purpose == Purpose::Scroll && !self.window_mode {
            "Drag over the part that scrolls, then let go   ·   Space: pick a window   ·   Esc: cancel"
        } else if self.window_mode {
            "Click a window to capture it   ·   Space: back to area   ·   Esc: cancel"
        } else {
            "Drag to select   ·   Space: window   ·   Enter: whole screen   ·   L: magnifier   ·   Esc: cancel"
        };
        let (w, h) = label_size(&self.fonts, text, 13.0 * self.scale);
        let mon = self.monitor_at(self.mouse.0, self.mouse.1);
        let x = mon.x + (mon.w - w as i32) / 2;
        let y = mon.y + (28.0 * self.scale) as i32;
        Some((text, RectI::new(x, y, w.ceil() as i32, h.ceil() as i32)))
    }

    /// Rectangles that this frame's decorations will occupy.
    fn decor_rects(&self) -> Vec<RectI> {
        let mut out = Vec::new();
        let (mx, my) = self.mouse;
        if self.anchor.is_none() && !self.window_mode && self.bounds().contains(mx, my) {
            let mon = self.monitor_at(mx, my);
            out.push(RectI::new(mon.x, my, mon.w, 1));
            out.push(RectI::new(mx, mon.y, 1, mon.h));
        }
        if let Some(sel) = self.sel {
            let o = sel.inflate(2);
            out.push(RectI::new(o.x, o.y, o.w, 2));
            out.push(RectI::new(o.x, o.bottom() - 2, o.w, 2));
            out.push(RectI::new(o.x, o.y, 2, o.h));
            out.push(RectI::new(o.right() - 2, o.y, 2, o.h));
        }
        if let Some((_, r)) = self.size_label() {
            out.push(r.inflate(1));
        }
        if let Some((outer, _)) = self.lens_rects() {
            out.push(outer.inflate(1));
        }
        if let Some((_, r)) = self.hint() {
            out.push(r.inflate(1));
        }
        let b = self.bounds();
        out.into_iter().map(|r| r.intersect(&b)).filter(|r| !r.is_empty()).collect()
    }

    /// Restore `r` to the plain screenshot, dimmed outside the selection.
    fn composite_base(&self, buf: &mut [u8], r: RectI) {
        let r = r.intersect(&self.bounds());
        if r.is_empty() {
            return;
        }
        let w = self.shot.w as usize;
        let n = r.w as usize * 4;
        for y in r.y..r.bottom() {
            let i = (y as usize * w + r.x as usize) * 4;
            buf[i..i + n].copy_from_slice(&self.shot.data[i..i + n]);
        }
        let Some(sel) = self.sel else { return };
        let mut cv = Canvas::new(buf, self.shot.w as i32, self.shot.h as i32);
        let s = sel.intersect(&r);
        if s.is_empty() {
            cv.dim(r);
            return;
        }
        cv.dim(RectI::new(r.x, r.y, r.w, s.y - r.y));
        cv.dim(RectI::new(r.x, s.bottom(), r.w, r.bottom() - s.bottom()));
        cv.dim(RectI::new(r.x, s.y, s.x - r.x, s.h));
        cv.dim(RectI::new(s.right(), s.y, r.right() - s.right(), s.h));
    }

    /// Repaint what changed since the last call and return the repainted rectangles.
    /// `buf` must be the same buffer every time, sized to the screenshot.
    pub fn render(&mut self, buf: &mut [u8]) -> Vec<RectI> {
        if buf.len() != self.shot.data.len() {
            return Vec::new();
        }
        let decor = self.decor_rects();
        let mut dirty: Vec<RectI> = Vec::new();
        if self.first {
            dirty.push(self.bounds());
            self.first = false;
        } else {
            dirty.append(&mut self.prev_decor);
            match (self.prev_sel, self.sel) {
                (a, b) if a == b => {}
                (Some(a), Some(b)) => {
                    // Only the ring between the old and new rectangles changes brightness.
                    let u = a.union(&b);
                    let i = a.intersect(&b);
                    if i.is_empty() {
                        dirty.push(u);
                    } else {
                        dirty.push(RectI::new(u.x, u.y, u.w, i.y - u.y));
                        dirty.push(RectI::new(u.x, i.bottom(), u.w, u.bottom() - i.bottom()));
                        dirty.push(RectI::new(u.x, i.y, i.x - u.x, i.h));
                        dirty.push(RectI::new(i.right(), i.y, u.right() - i.right(), i.h));
                    }
                }
                // Dimming switched on or off, which touches every pixel.
                _ => dirty.push(self.bounds()),
            }
            dirty.extend(decor.iter().copied());
        }
        dirty.retain(|r| !r.is_empty());
        for r in &dirty {
            self.composite_base(buf, *r);
        }
        self.draw_decor(buf);
        self.prev_decor = decor;
        self.prev_sel = self.sel;
        dirty
    }

    fn draw_decor(&self, buf: &mut [u8]) {
        let (w, h) = (self.shot.w as i32, self.shot.h as i32);
        let s = self.scale;
        let (mx, my) = self.mouse;

        if self.anchor.is_none() && !self.window_mode && self.bounds().contains(mx, my) {
            let mon = self.monitor_at(mx, my);
            contrast_line(buf, w, h, RectI::new(mon.x, my, mon.w, 1));
            contrast_line(buf, w, h, RectI::new(mx, mon.y, 1, mon.h));
        }

        let mut cv = Canvas::new(buf, w, h);
        if let Some(sel) = self.sel {
            cv.frame(sel.inflate(2), 1, Rgba::rgba(0, 0, 0, 140));
            cv.frame(sel.inflate(1), 1, Rgba::WHITE);
        }
        if let Some((text, r)) = self.size_label() {
            cv.label(&self.fonts, r.x as f32, r.y as f32, &text, 12.0 * s, Rgba::WHITE, Rgba::rgba(0, 0, 0, 210));
        }
        if let Some((text, r)) = self.hint() {
            cv.label(&self.fonts, r.x as f32, r.y as f32, text, 13.0 * s, Rgba::WHITE, Rgba::rgba(0, 0, 0, 200));
        }

        if let Some((outer, lens)) = self.lens_rects() {
            let cell = lens.w / LENS_PIXELS;
            let half = LENS_PIXELS / 2;
            cv.fill(outer.inflate(1), Rgba::rgb(0xF2, 0xF2, 0xF2));
            cv.fill(outer, Rgba::rgb(0x12, 0x13, 0x15));
            let src = RectI::new(mx - half, my - half, LENS_PIXELS, LENS_PIXELS);
            let ox = (lens.x - src.x * cell) as f32;
            let oy = (lens.y - src.y * cell) as f32;
            blit_scaled(cv.buf, w, h, lens, &self.shot, src, ox, oy, cell as f32);
            let grid = Rgba::rgba(0, 0, 0, 36);
            for i in 1..LENS_PIXELS {
                cv.fill(RectI::new(lens.x + i * cell, lens.y, 1, lens.h), grid);
                cv.fill(RectI::new(lens.x, lens.y + i * cell, lens.w, 1), grid);
            }
            let centre = RectI::new(lens.x + half * cell, lens.y + half * cell, cell + 1, cell + 1);
            cv.frame(centre.inflate(1), 1, Rgba::BLACK);
            cv.frame(centre, 1, Rgba::WHITE);

            let px = 11.5 * s;
            let lm = self.fonts.line_metrics(px, false);
            let label_top = lens.bottom() as f32;
            let label_h = (outer.bottom() - lens.bottom()) as f32;
            let baseline = label_top + (label_h - (lm.ascent + lm.descent)) * 0.5 + lm.ascent;
            let pos = format!("{}, {}", mx, my);
            cv.text_clipped(&self.fonts, outer, lens.x as f32 + 2.0 * s, baseline, &pos, px, false, Rgba::rgb(0xE3, 0xE5, 0xEA));
            if let Some(c) = self.shot.pixel(mx, my) {
                let hex = c.hex();
                let tw = self.fonts.measure(&hex, px, false);
                let x = lens.right() as f32 - tw - 2.0 * s;
                cv.text_clipped(&self.fonts, outer, x, baseline, &hex, px, false, Rgba::rgb(0xE3, 0xE5, 0xEA));
            }
        }
    }
}

/// Draw a one-pixel line that stays visible on any background by picking black or white per pixel.
fn contrast_line(buf: &mut [u8], w: i32, h: i32, r: RectI) {
    let r = r.intersect(&RectI::new(0, 0, w, h));
    for y in r.y..r.bottom() {
        let row = (y as usize * w as usize + r.x as usize) * 4;
        for p in buf[row..row + r.w as usize * 4].chunks_exact_mut(4) {
            let bright = p[0] as u32 + p[1] as u32 + p[2] as u32 > 384;
            let v = if bright { 30 } else { 235 };
            p[0] = v;
            p[1] = v;
            p[2] = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlay() -> Option<Overlay> {
        let fonts = Rc::new(Fonts::load_system()?);
        let shot = Image::filled(400, 300, Rgba::rgb(200, 200, 200));
        Some(Overlay::new(shot, vec![RectI::new(0, 0, 400, 300)], vec![RectI::new(50, 40, 200, 150)], fonts, 1.0, true))
    }

    fn drag(o: &mut Overlay, from: (f32, f32), to: (f32, f32), mods: Mods) -> OverlayAction {
        o.handle(Event::MouseMove { x: from.0, y: from.1 }, mods);
        o.handle(Event::MouseDown { button: Button::Left, x: from.0, y: from.1 }, mods);
        o.handle(Event::MouseMove { x: to.0, y: to.1 }, mods);
        o.handle(Event::MouseUp { button: Button::Left, x: to.0, y: to.1 }, mods)
    }

    #[test]
    fn drag_selects_normalised_rect() {
        let Some(mut o) = overlay() else { return };
        assert_eq!(drag(&mut o, (120.0, 90.0), (20.0, 30.0), Mods::NONE), OverlayAction::Select(RectI::new(20, 30, 100, 60)));
    }

    #[test]
    fn shift_makes_a_square() {
        let Some(mut o) = overlay() else { return };
        assert_eq!(drag(&mut o, (10.0, 10.0), (110.0, 60.0), Mods::SHIFT), OverlayAction::Select(RectI::new(10, 10, 100, 100)));
    }

    #[test]
    fn stray_click_does_not_select() {
        let Some(mut o) = overlay() else { return };
        assert_eq!(drag(&mut o, (10.0, 10.0), (11.0, 11.0), Mods::NONE), OverlayAction::None);
        assert_eq!(o.selection(), None);
    }

    #[test]
    fn space_switches_to_window_picking() {
        let Some(mut o) = overlay() else { return };
        o.handle(Event::MouseMove { x: 100.0, y: 100.0 }, Mods::NONE);
        o.handle(Event::KeyDown(Key::Space), Mods::NONE);
        assert_eq!(o.selection(), Some(RectI::new(50, 40, 200, 150)));
        let a = o.handle(Event::MouseUp { button: Button::Left, x: 100.0, y: 100.0 }, Mods::NONE);
        assert_eq!(a, OverlayAction::Select(RectI::new(50, 40, 200, 150)));
    }

    #[test]
    fn enter_without_selection_takes_the_monitor() {
        let Some(mut o) = overlay() else { return };
        o.handle(Event::MouseMove { x: 5.0, y: 5.0 }, Mods::NONE);
        assert_eq!(o.handle(Event::KeyDown(Key::Enter), Mods::NONE), OverlayAction::Select(RectI::new(0, 0, 400, 300)));
    }

    #[test]
    fn incremental_render_matches_full_render() {
        let Some(mut o) = overlay() else { return };
        let mut buf = vec![0u8; 400 * 300 * 4];
        o.handle(Event::MouseMove { x: 60.0, y: 60.0 }, Mods::NONE);
        o.render(&mut buf);
        o.handle(Event::MouseDown { button: Button::Left, x: 60.0, y: 60.0 }, Mods::NONE);
        for step in 1..20 {
            let p = 60.0 + step as f32 * 9.0;
            o.handle(Event::MouseMove { x: p, y: p * 0.7 }, Mods::NONE);
            o.render(&mut buf);
        }
        // A from-scratch repaint of the same state must produce identical pixels.
        let mut fresh = vec![0u8; buf.len()];
        o.first = true;
        o.render(&mut fresh);
        assert!(buf == fresh, "dirty-rect rendering drifted from a full repaint");
    }
}
