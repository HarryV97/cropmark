//! Raster image type and the pixel operations the editor needs.
//!
//! Pixels are stored as premultiplied BGRA8, which is what GDI hands us for a screen capture and
//! what it wants back for display, so a capture reaches the screen without any conversion.

use crate::color::Rgba;
use crate::geom::RectI;

#[derive(Clone)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Image {
    /// Transparent image.
    pub fn new(w: u32, h: u32) -> Self {
        Self { w, h, data: vec![0; w as usize * h as usize * 4] }
    }

    pub fn filled(w: u32, h: u32, c: Rgba) -> Self {
        let mut img = Self::new(w, h);
        let px = [c.b, c.g, c.r, c.a];
        for d in img.data.chunks_exact_mut(4) {
            d.copy_from_slice(&px);
        }
        img
    }

    pub fn from_bgra(w: u32, h: u32, data: Vec<u8>) -> Self {
        assert_eq!(data.len(), w as usize * h as usize * 4);
        Self { w, h, data }
    }

    /// Takes straight-alpha RGBA (e.g. decoded PNG) and converts to the internal layout.
    pub fn from_rgba(w: u32, h: u32, mut data: Vec<u8>) -> Self {
        assert_eq!(data.len(), w as usize * h as usize * 4);
        for p in data.chunks_exact_mut(4) {
            let a = p[3] as u32;
            let (r, g, b) = (p[0] as u32, p[1] as u32, p[2] as u32);
            p[0] = ((b * a + 127) / 255) as u8;
            p[1] = ((g * a + 127) / 255) as u8;
            p[2] = ((r * a + 127) / 255) as u8;
        }
        Self { w, h, data }
    }

    /// Straight-alpha RGBA copy, for encoders.
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = self.data.clone();
        for p in out.chunks_exact_mut(4) {
            let a = p[3] as u32;
            let (b, g, r) = (p[0] as u32, p[1] as u32, p[2] as u32);
            if a == 255 || a == 0 {
                p[0] = r as u8;
                p[2] = b as u8;
            } else {
                p[0] = ((r * 255 + a / 2) / a).min(255) as u8;
                p[1] = ((g * 255 + a / 2) / a).min(255) as u8;
                p[2] = ((b * 255 + a / 2) / a).min(255) as u8;
            }
        }
        out
    }

    pub fn rect(&self) -> RectI {
        RectI::new(0, 0, self.w as i32, self.h as i32)
    }

    pub fn pixel(&self, x: i32, y: i32) -> Option<Rgba> {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return None;
        }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        Some(Rgba::rgba(self.data[i + 2], self.data[i + 1], self.data[i], self.data[i + 3]))
    }

    /// Copy of the part of the image inside `r` (clipped to the image).
    pub fn crop(&self, r: RectI) -> Image {
        let r = r.intersect(&self.rect());
        let mut out = Image::new(r.w.max(0) as u32, r.h.max(0) as u32);
        if r.is_empty() {
            return out;
        }
        let row = r.w as usize * 4;
        for y in 0..r.h as usize {
            let s = ((r.y as usize + y) * self.w as usize + r.x as usize) * 4;
            out.data[y * row..(y + 1) * row].copy_from_slice(&self.data[s..s + row]);
        }
        out
    }

    /// Opaque copy of `src` with its top-left at (`dx`, `dy`), clipped to this image.
    pub fn blit(&mut self, src: &Image, dx: i32, dy: i32) {
        let dst_r = RectI::new(dx, dy, src.w as i32, src.h as i32).intersect(&self.rect());
        if dst_r.is_empty() {
            return;
        }
        let row = dst_r.w as usize * 4;
        for y in 0..dst_r.h {
            let sy = (dst_r.y + y - dy) as usize;
            let sx = (dst_r.x - dx) as usize;
            let s = (sy * src.w as usize + sx) * 4;
            let d = ((dst_r.y + y) as usize * self.w as usize + dst_r.x as usize) * 4;
            self.data[d..d + row].copy_from_slice(&src.data[s..s + row]);
        }
    }
}

/// Turn a picture upright according to an EXIF orientation value (1 to 8). Phone cameras
/// store pixels as the sensor saw them and record the needed turn instead of applying it.
pub fn oriented(img: &Image, orientation: u16) -> Image {
    let (w, h) = (img.w as usize, img.h as usize);
    // For each output pixel, which input pixel it comes from.
    let (ow, oh, src): (usize, usize, Box<dyn Fn(usize, usize) -> (usize, usize)>) = match orientation {
        2 => (w, h, Box::new(move |x, y| (w - 1 - x, y))),
        3 => (w, h, Box::new(move |x, y| (w - 1 - x, h - 1 - y))),
        4 => (w, h, Box::new(move |x, y| (x, h - 1 - y))),
        5 => (h, w, Box::new(|x, y| (y, x))),
        6 => (h, w, Box::new(move |x, y| (y, h - 1 - x))),
        7 => (h, w, Box::new(move |x, y| (w - 1 - y, h - 1 - x))),
        8 => (h, w, Box::new(move |x, y| (w - 1 - y, x))),
        _ => return img.clone(),
    };
    let mut out = Image::new(ow as u32, oh as u32);
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = src(x, y);
            let s = (sy * w + sx) * 4;
            let d = (y * ow + x) * 4;
            out.data[d..d + 4].copy_from_slice(&img.data[s..s + 4]);
        }
    }
    out
}

/// Blur the pixels inside `r` in place. Three box passes approximate a gaussian.
pub fn blur_rect(img: &mut Image, r: RectI, radius: u32) {
    let r = r.intersect(&img.rect());
    if r.is_empty() || radius == 0 {
        return;
    }
    let (w, h) = (r.w as usize, r.h as usize);
    let mut a = img.crop(r).data;
    let mut b = vec![0u8; a.len()];
    let rad = radius as usize;
    for _ in 0..3 {
        box_pass(&a, &mut b, w, h, rad, true);
        box_pass(&b, &mut a, w, h, rad, false);
    }
    img.blit(&Image::from_bgra(w as u32, h as u32, a), r.x, r.y);
}

/// One horizontal or vertical box-blur pass with clamped edges, using a running sum.
fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, rad: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let idx = |line: usize, i: usize| -> usize {
        if horizontal {
            (line * w + i) * 4
        } else {
            (i * w + line) * 4
        }
    };
    let win = (2 * rad + 1) as u32;
    for line in 0..lines {
        let mut sum = [0u32; 4];
        // Window centred on element 0: `rad + 1` copies of the first element plus the next `rad`.
        for k in 0..=2 * rad {
            let i = k.saturating_sub(rad).min(len - 1);
            let p = idx(line, i);
            for c in 0..4 {
                sum[c] += src[p + c] as u32;
            }
        }
        for i in 0..len {
            let p = idx(line, i);
            for c in 0..4 {
                dst[p + c] = ((sum[c] + win / 2) / win) as u8;
            }
            let add = idx(line, (i + rad + 1).min(len - 1));
            let sub = idx(line, i.saturating_sub(rad));
            for c in 0..4 {
                sum[c] = sum[c] + src[add + c] as u32 - src[sub + c] as u32;
            }
        }
    }
}

/// Replace the pixels inside `r` with `block`-sized squares of their average colour.
pub fn pixelate_rect(img: &mut Image, r: RectI, block: u32) {
    let r = r.intersect(&img.rect());
    if r.is_empty() || block < 2 {
        return;
    }
    let iw = img.w as usize;
    let block = block as i32;
    let mut by = r.y;
    while by < r.bottom() {
        let bh = block.min(r.bottom() - by);
        let mut bx = r.x;
        while bx < r.right() {
            let bw = block.min(r.right() - bx);
            let mut sum = [0u32; 4];
            for y in by..by + bh {
                let row = (y as usize * iw + bx as usize) * 4;
                for p in img.data[row..row + bw as usize * 4].chunks_exact(4) {
                    for c in 0..4 {
                        sum[c] += p[c] as u32;
                    }
                }
            }
            let n = (bw * bh) as u32;
            let px = [
                ((sum[0] + n / 2) / n) as u8,
                ((sum[1] + n / 2) / n) as u8,
                ((sum[2] + n / 2) / n) as u8,
                ((sum[3] + n / 2) / n) as u8,
            ];
            for y in by..by + bh {
                let row = (y as usize * iw + bx as usize) * 4;
                for p in img.data[row..row + bw as usize * 4].chunks_exact_mut(4) {
                    p.copy_from_slice(&px);
                }
            }
            bx += block;
        }
        by += block;
    }
}

/// Multiply the colour of every pixel inside `r` by `keep`/256 (darken), leaving alpha alone.
pub fn darken_rect(img: &mut Image, r: RectI, keep: u32) {
    let r = r.intersect(&img.rect());
    if r.is_empty() {
        return;
    }
    let iw = img.w as usize;
    for y in r.y..r.bottom() {
        let row = (y as usize * iw + r.x as usize) * 4;
        for p in img.data[row..row + r.w as usize * 4].chunks_exact_mut(4) {
            p[0] = ((p[0] as u32 * keep) >> 8) as u8;
            p[1] = ((p[1] as u32 * keep) >> 8) as u8;
            p[2] = ((p[2] as u32 * keep) >> 8) as u8;
        }
    }
}

/// Smoothly enlarge an image by `factor` (bilinear). Text recognition is far more accurate on
/// text that is a few dozen pixels tall than on the 11 to 14 pixel text of a typical screen.
pub fn upscale_bilinear(src: &Image, factor: f32) -> Image {
    let w = ((src.w as f32 * factor).round() as u32).max(1);
    let h = ((src.h as f32 * factor).round() as u32).max(1);
    let mut out = Image::new(w, h);
    if src.w == 0 || src.h == 0 {
        return out;
    }
    let (sw, sh) = (src.w as usize, src.h as usize);
    // Fixed-point (8 fractional bits) sample positions for each output column.
    let xs: Vec<(usize, usize, u32)> = (0..w)
        .map(|x| {
            let fx = ((x as f32 + 0.5) / factor - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as usize;
            (x0, (x0 + 1).min(sw - 1), ((fx - x0 as f32) * 256.0) as u32)
        })
        .collect();
    for y in 0..h as usize {
        let fy = ((y as f32 + 0.5) / factor - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = ((fy - y0 as f32) * 256.0) as u32;
        let (r0, r1) = (&src.data[y0 * sw * 4..(y0 + 1) * sw * 4], &src.data[y1 * sw * 4..(y1 + 1) * sw * 4]);
        let row = &mut out.data[y * w as usize * 4..(y + 1) * w as usize * 4];
        for (o, &(x0, x1, wx)) in row.chunks_exact_mut(4).zip(xs.iter()) {
            for c in 0..4 {
                let top = r0[x0 * 4 + c] as u32 * (256 - wx) + r0[x1 * 4 + c] as u32 * wx;
                let bottom = r1[x0 * 4 + c] as u32 * (256 - wx) + r1[x1 * 4 + c] as u32 * wx;
                o[c] = ((top * (256 - wy) + bottom * wy + 32768) >> 16) as u8;
            }
        }
    }
    out
}

/// Draw `src` into a BGRA destination buffer so that image pixel (0, 0) would land at
/// (`ox`, `oy`) and each image pixel covers `zoom` destination pixels.
///
/// Only the part of the image inside `src_clip` is drawn and only destination pixels inside
/// `clip` are written. Zooming in uses nearest-neighbour so pixels stay crisp for inspection;
/// zooming out averages the covered source pixels so text stays legible.
#[allow(clippy::too_many_arguments)]
pub fn blit_scaled(
    dst: &mut [u8],
    dst_w: i32,
    dst_h: i32,
    clip: RectI,
    src: &Image,
    src_clip: RectI,
    ox: f32,
    oy: f32,
    zoom: f32,
) {
    let src_clip = src_clip.intersect(&src.rect());
    if src_clip.is_empty() || zoom <= 0.0 {
        return;
    }
    // Destination rectangle covered by the visible part of the image.
    let x0 = (ox + src_clip.x as f32 * zoom).round() as i32;
    let y0 = (oy + src_clip.y as f32 * zoom).round() as i32;
    let x1 = (ox + src_clip.right() as f32 * zoom).round() as i32;
    let y1 = (oy + src_clip.bottom() as f32 * zoom).round() as i32;
    let area = RectI::new(x0, y0, x1 - x0, y1 - y0)
        .intersect(&clip)
        .intersect(&RectI::new(0, 0, dst_w, dst_h));
    if area.is_empty() {
        return;
    }
    let sw = src.w as usize;
    let dw = dst_w as usize;
    let inv = 1.0 / zoom;
    let (cx0, cx1) = (src_clip.x, src_clip.right() - 1);
    let (cy0, cy1) = (src_clip.y, src_clip.bottom() - 1);

    if zoom >= 1.0 {
        // Nearest neighbour. Map every destination column to a source column once.
        let xs: Vec<usize> = (area.x..area.right())
            .map(|dx| (((dx as f32 + 0.5 - ox) * inv).floor() as i32).clamp(cx0, cx1) as usize)
            .collect();
        let identity = zoom == 1.0;
        let mut prev_sy = i32::MIN;
        for dy in area.y..area.bottom() {
            let sy = (((dy as f32 + 0.5 - oy) * inv).floor() as i32).clamp(cy0, cy1);
            let d = (dy as usize * dw + area.x as usize) * 4;
            let n = area.w as usize * 4;
            if sy == prev_sy {
                // Same source row as the line above: duplicate it instead of resampling.
                dst.copy_within(d - dw * 4..d - dw * 4 + n, d);
                continue;
            }
            prev_sy = sy;
            let srow = sy as usize * sw * 4;
            if identity {
                let s = srow + xs[0] * 4;
                dst[d..d + n].copy_from_slice(&src.data[s..s + n]);
            } else {
                let out = &mut dst[d..d + n];
                for (o, &sx) in out.chunks_exact_mut(4).zip(xs.iter()) {
                    let s = srow + sx * 4;
                    o.copy_from_slice(&src.data[s..s + 4]);
                }
            }
        }
    } else {
        // Area average. Each destination pixel covers a small block of source pixels.
        let spans: Vec<(usize, usize)> = (area.x..area.right())
            .map(|dx| {
                let a = (((dx as f32 - ox) * inv).floor() as i32).clamp(cx0, cx1);
                let b = ((((dx + 1) as f32 - ox) * inv).floor() as i32).clamp(a + 1, cx1 + 1);
                (a as usize, b as usize)
            })
            .collect();
        let mut acc = vec![[0u32; 4]; area.w as usize];
        for dy in area.y..area.bottom() {
            let ya = (((dy as f32 - oy) * inv).floor() as i32).clamp(cy0, cy1);
            let yb = ((((dy + 1) as f32 - oy) * inv).floor() as i32).clamp(ya + 1, cy1 + 1);
            for a in acc.iter_mut() {
                *a = [0; 4];
            }
            for sy in ya..yb {
                let srow = sy as usize * sw * 4;
                for (a, &(xa, xb)) in acc.iter_mut().zip(spans.iter()) {
                    for p in src.data[srow + xa * 4..srow + xb * 4].chunks_exact(4) {
                        a[0] += p[0] as u32;
                        a[1] += p[1] as u32;
                        a[2] += p[2] as u32;
                        a[3] += p[3] as u32;
                    }
                }
            }
            let rows = (yb - ya) as u32;
            let d = (dy as usize * dw + area.x as usize) * 4;
            let out = &mut dst[d..d + area.w as usize * 4];
            for ((o, a), &(xa, xb)) in out.chunks_exact_mut(4).zip(acc.iter()).zip(spans.iter()) {
                let n = rows * (xb - xa) as u32;
                o[0] = ((a[0] + n / 2) / n) as u8;
                o[1] = ((a[1] + n / 2) / n) as u8;
                o[2] = ((a[2] + n / 2) / n) as u8;
                o[3] = ((a[3] + n / 2) / n) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(w: u32, h: u32) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                let i = ((y * w + x) * 4) as usize;
                img.data[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        img
    }

    /// 3 x 2 picture whose pixels are numbered 0..6 in reading order (in the blue channel).
    fn numbered() -> Image {
        let mut img = Image::new(3, 2);
        for i in 0..6 {
            img.data[i * 4..i * 4 + 4].copy_from_slice(&[i as u8, 0, 0, 255]);
        }
        img
    }

    fn layout(img: &Image) -> Vec<Vec<u8>> {
        (0..img.h).map(|y| (0..img.w).map(|x| img.pixel(x as i32, y as i32).unwrap().b).collect()).collect()
    }

    #[test]
    fn every_exif_orientation_turns_the_picture_upright() {
        // Stored:  0 1 2
        //          3 4 5
        let img = numbered();
        assert_eq!(layout(&oriented(&img, 1)), vec![vec![0, 1, 2], vec![3, 4, 5]]);
        assert_eq!(layout(&oriented(&img, 2)), vec![vec![2, 1, 0], vec![5, 4, 3]], "mirrored");
        assert_eq!(layout(&oriented(&img, 3)), vec![vec![5, 4, 3], vec![2, 1, 0]], "upside down");
        assert_eq!(layout(&oriented(&img, 4)), vec![vec![3, 4, 5], vec![0, 1, 2]], "flipped");
        assert_eq!(layout(&oriented(&img, 5)), vec![vec![0, 3], vec![1, 4], vec![2, 5]], "transposed");
        assert_eq!(layout(&oriented(&img, 6)), vec![vec![3, 0], vec![4, 1], vec![5, 2]], "turned clockwise");
        assert_eq!(layout(&oriented(&img, 7)), vec![vec![5, 2], vec![4, 1], vec![3, 0]], "transverse");
        assert_eq!(layout(&oriented(&img, 8)), vec![vec![2, 5], vec![1, 4], vec![0, 3]], "turned anticlockwise");
        assert_eq!(layout(&oriented(&img, 0)), layout(&img), "unknown values change nothing");
    }

    #[test]
    fn rgba_round_trip_swaps_channels() {
        let img = Image::from_rgba(1, 1, vec![10, 20, 30, 255]);
        assert_eq!(img.data, vec![30, 20, 10, 255]);
        assert_eq!(img.to_rgba(), vec![10, 20, 30, 255]);
        assert_eq!(img.pixel(0, 0), Some(Rgba::rgb(10, 20, 30)));
    }

    #[test]
    fn crop_clips_to_bounds() {
        let img = checker(8, 8);
        let c = img.crop(RectI::new(6, 6, 10, 10));
        assert_eq!((c.w, c.h), (2, 2));
        assert_eq!(c.pixel(0, 0), img.pixel(6, 6));
    }

    #[test]
    fn blur_of_flat_colour_is_unchanged() {
        let mut img = Image::filled(20, 20, Rgba::rgb(40, 80, 120));
        let before = img.data.clone();
        blur_rect(&mut img, RectI::new(2, 2, 12, 12), 4);
        assert_eq!(img.data, before);
    }

    #[test]
    fn blur_only_touches_its_rect() {
        let mut img = checker(16, 16);
        let before = img.clone();
        blur_rect(&mut img, RectI::new(4, 4, 8, 8), 3);
        assert_eq!(img.pixel(0, 0), before.pixel(0, 0));
        assert_eq!(img.pixel(15, 15), before.pixel(15, 15));
        let mid = img.pixel(8, 8).unwrap();
        assert!(mid.r > 90 && mid.r < 165, "checker should blur to mid grey, got {}", mid.r);
    }

    #[test]
    fn pixelate_makes_uniform_blocks() {
        let mut img = checker(8, 8);
        pixelate_rect(&mut img, RectI::new(0, 0, 8, 8), 4);
        assert_eq!(img.pixel(0, 0), img.pixel(3, 3));
        let p = img.pixel(1, 1).unwrap();
        assert!((p.r as i32 - 128).abs() <= 1);
    }

    #[test]
    fn upscale_doubles_size_and_blends_between_pixels() {
        let mut img = Image::filled(2, 1, Rgba::BLACK);
        img.data[4..8].copy_from_slice(&[255, 255, 255, 255]);
        let big = upscale_bilinear(&img, 2.0);
        assert_eq!((big.w, big.h), (4, 2));
        assert_eq!(big.pixel(0, 0), Some(Rgba::BLACK));
        assert_eq!(big.pixel(3, 1), Some(Rgba::WHITE));
        let mid = big.pixel(1, 0).unwrap().r;
        assert!(mid > 30 && mid < 120, "expected a blend, got {mid}");
        // A flat colour must stay exactly that colour.
        let flat = upscale_bilinear(&Image::filled(3, 3, Rgba::rgb(40, 80, 120)), 2.5);
        assert!(flat.data.chunks_exact(4).all(|p| p == [120, 80, 40, 255]));
    }

    #[test]
    fn blit_scaled_identity_copies_pixels() {
        let src = checker(4, 4);
        let mut dst = vec![7u8; 6 * 6 * 4];
        blit_scaled(&mut dst, 6, 6, RectI::new(0, 0, 6, 6), &src, src.rect(), 1.0, 1.0, 1.0);
        // Untouched border.
        assert_eq!(&dst[0..4], &[7, 7, 7, 7]);
        // (1,1) in dst is (0,0) in src.
        let i = (6 + 1) * 4;
        assert_eq!(&dst[i..i + 4], &src.data[0..4]);
    }

    #[test]
    fn blit_scaled_zoom_in_repeats_pixels() {
        let src = checker(2, 2);
        let mut dst = vec![0u8; 8 * 8 * 4];
        blit_scaled(&mut dst, 8, 8, RectI::new(0, 0, 8, 8), &src, src.rect(), 0.0, 0.0, 4.0);
        let px = |x: usize, y: usize| dst[(y * 8 + x) * 4];
        assert_eq!(px(0, 0), 255);
        assert_eq!(px(3, 3), 255);
        assert_eq!(px(4, 0), 0);
        assert_eq!(px(4, 4), 255);
    }

    #[test]
    fn blit_scaled_zoom_out_averages() {
        let src = checker(8, 8);
        let mut dst = vec![0u8; 4 * 4 * 4];
        blit_scaled(&mut dst, 4, 4, RectI::new(0, 0, 4, 4), &src, src.rect(), 0.0, 0.0, 0.5);
        for p in dst.chunks_exact(4) {
            assert!((p[0] as i32 - 128).abs() <= 1);
        }
    }
}
