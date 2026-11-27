//! Stitching for scrolling capture.
//!
//! The shell scrolls a window a little, grabs the same screen rectangle again, and hands each
//! frame to a [`Stitcher`]. The stitcher works out how far the content moved by matching rows
//! between consecutive frames, and appends only the rows that are new.
//!
//! Three things make real pages harder than "find the overlap":
//!
//! - **Fixed parts.** Toolbars and footers inside the rectangle do not move. Rows that are
//!   identical at the same position in two frames that otherwise differ are treated as fixed,
//!   kept once (top from the first frame, bottom from the last) and left out of the matching.
//!   Mistaking blank scrolling rows for fixed ones is harmless: every row of content passes
//!   through the whole scrolling area, so a narrower band still sees all of it.
//! - **Things that change by themselves.** A blinking caret or an animation makes a few rows
//!   differ, so a match only needs most rows to agree.
//! - **Blank stretches.** Uniform rows match at any offset, so they count for nothing; an offset
//!   is only trusted if enough rows with actual content line up.

use crate::image::Image;

/// Share of compared rows that must agree for an offset to be accepted.
const MATCH_RATIO: f32 = 0.9;
/// Fewest content-bearing rows that must line up before an offset is believed.
const MIN_INFORMATIVE: usize = 6;
/// Smallest scrolling band worth matching in; below this, fixed-row detection is ignored.
const MIN_BAND: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowSig {
    hash: u64,
    /// Every pixel in the row is the same colour, so the row carries no positional information.
    flat: bool,
}

#[derive(Clone, Debug)]
pub struct FrameSig {
    rows: Vec<RowSig>,
    /// Hash of the whole frame, for cheap "did anything change?" checks.
    pub whole: u64,
}

/// Width of the strip at the right edge where a scrollbar may be, for a frame `w` pixels wide.
fn edge_strip(w: usize) -> usize {
    if w > 80 {
        (w / 25).clamp(18, 48)
    } else {
        0
    }
}

/// Fingerprint each row of a frame. The rightmost strip is ignored because that is where a
/// scrollbar lives, and its thumb moves on every step.
pub fn signature(img: &Image) -> FrameSig {
    let w = img.w as usize;
    let used = (w - edge_strip(w)).max(1);
    let mut rows = Vec::with_capacity(img.h as usize);
    let mut whole: u64 = 0xcbf29ce484222325;
    for y in 0..img.h as usize {
        let row = &img.data[y * w * 4..(y * w + used) * 4];
        let first = [row[0], row[1], row[2]];
        let mut hash: u64 = 0xcbf29ce484222325;
        let mut flat = true;
        for p in row.chunks_exact(4) {
            let v = u32::from_le_bytes([p[0], p[1], p[2], 0]) as u64;
            hash = (hash ^ v).wrapping_mul(0x100000001b3);
            flat &= p[0] == first[0] && p[1] == first[1] && p[2] == first[2];
        }
        whole = (whole ^ hash).wrapping_mul(0x100000001b3);
        rows.push(RowSig { hash, flat });
    }
    FrameSig { rows, whole }
}

/// Count the rows at the top and at the bottom that are identical in both frames.
fn fixed_bands(prev: &[RowSig], next: &[RowSig]) -> (usize, usize) {
    let h = prev.len().min(next.len());
    let top = (0..h).take_while(|&y| prev[y].hash == next[y].hash).count();
    let bottom = (0..h - top).take_while(|&i| prev[h - 1 - i].hash == next[h - 1 - i].hash).count();
    if h - top - bottom < MIN_BAND {
        (0, 0)
    } else {
        (top, bottom)
    }
}

/// How many rows the content moved up between `prev` and `next`, looking only at the band
/// between `top` fixed rows and `bottom` fixed rows. `hint` is the distance expected from the
/// previous step and breaks ties, which matters for content that repeats.
fn find_offset(prev: &[RowSig], next: &[RowSig], top: usize, bottom: usize, hint: Option<usize>) -> Option<usize> {
    let h = prev.len().min(next.len());
    if top + bottom >= h {
        return None;
    }
    let end = h - bottom;
    let band = end - top;
    let min_overlap = (band / 8).max(12).min(band.saturating_sub(1));
    let mut best: Option<(usize, f32, usize)> = None;
    for s in 1..=band.saturating_sub(min_overlap) {
        let (mut total, mut matched, mut informative) = (0usize, 0usize, 0usize);
        for y in top..end - s {
            let (n, p) = (next[y], prev[y + s]);
            total += 1;
            if n.hash == p.hash {
                matched += 1;
                if !n.flat {
                    informative += 1;
                }
            }
        }
        if total == 0 || informative < MIN_INFORMATIVE {
            continue;
        }
        let ratio = matched as f32 / total as f32;
        if ratio < MATCH_RATIO {
            continue;
        }
        let closeness = |s: usize| hint.map_or(s, |h| s.abs_diff(h));
        let better = match best {
            None => true,
            // Prefer a clearly better match; among equals, the one nearest the expected distance.
            Some((bs, br, _)) => ratio > br + 0.02 || ((ratio - br).abs() <= 0.02 && closeness(s) < closeness(bs)),
        };
        if better {
            best = Some((s, ratio, informative));
        }
    }
    best.map(|(s, _, _)| s)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The frame is the same as the last one: nothing scrolled.
    Unchanged,
    /// This many new rows were appended.
    Added(u32),
    /// The frame changed but could not be lined up with the previous one.
    Lost,
}

pub struct Stitcher {
    w: u32,
    h: u32,
    /// Finished rows so far: the first frame down to the bottom of the scrolling band, then
    /// every strip of new content.
    canvas: Vec<u8>,
    rows: u32,
    last: Image,
    last_sig: FrameSig,
    /// Fixed rows at the top and bottom, decided the first time the content moves.
    bands: Option<(usize, usize)>,
    last_offset: Option<usize>,
    max_rows: u32,
    /// For each column of the right-edge strip, in how many steps it failed to move with the
    /// content. A scrollbar fails nearly every time; real content never does.
    strip_bad: Vec<u32>,
    steps: u32,
}

impl Stitcher {
    pub fn new(first: Image, max_rows: u32) -> Self {
        let last_sig = signature(&first);
        let strip = edge_strip(first.w as usize);
        Self {
            w: first.w,
            h: first.h,
            canvas: first.data.clone(),
            rows: first.h,
            last: first,
            last_sig,
            bands: None,
            last_offset: None,
            max_rows: max_rows.max(1),
            strip_bad: vec![0; strip],
            steps: 0,
        }
    }

    /// Height the finished picture would have right now.
    pub fn height(&self) -> u32 {
        self.rows + self.bands.map_or(0, |(_, b)| b as u32)
    }

    pub fn is_full(&self) -> bool {
        self.height() >= self.max_rows
    }

    /// Rows the content moved on the last successful step.
    pub fn last_offset(&self) -> Option<u32> {
        self.last_offset.map(|s| s as u32)
    }

    /// Height of the part of each frame that actually scrolls.
    pub fn band_height(&self) -> u32 {
        match self.bands {
            Some((t, b)) => self.h - t as u32 - b as u32,
            None => self.h,
        }
    }

    /// Drop `n` rows from the end of the canvas.
    fn truncate(&mut self, n: usize) {
        self.rows -= n as u32;
        self.canvas.truncate(self.rows as usize * self.w as usize * 4);
    }

    /// Offer the next frame, with `expected` being the distance the shell thinks it scrolled.
    pub fn push(&mut self, frame: &Image, sig: FrameSig, expected: Option<u32>) -> Step {
        if frame.w != self.w || frame.h != self.h {
            return Step::Lost;
        }
        if sig.whole == self.last_sig.whole {
            return Step::Unchanged;
        }
        let h = self.h as usize;
        let hint = expected.map(|e| e as usize).or(self.last_offset);
        let fresh = fixed_bands(&self.last_sig.rows, &sig.rows);

        // Bands decided earlier are kept unless matching fails with them, in which case this
        // pair gets a say: a toolbar can appear or grow once the page starts moving.
        let mut attempts: Vec<(usize, usize)> = Vec::new();
        match self.bands {
            Some(b) => {
                attempts.push(b);
                let wider = (b.0.max(fresh.0), b.1.max(fresh.1));
                if wider != b && h - wider.0 - wider.1 >= MIN_BAND {
                    attempts.push(wider);
                }
            }
            None => {
                attempts.push(fresh);
                if fresh != (0, 0) {
                    attempts.push((0, 0));
                }
            }
        }
        let found = attempts.iter().find_map(|&(t, b)| find_offset(&self.last_sig.rows, &sig.rows, t, b, hint).map(|s| (s, t, b)));
        let Some((s, top, bottom)) = found else { return Step::Lost };

        // The canvas must end exactly at the bottom of the scrolling band of the last frame.
        match self.bands {
            None => self.truncate(bottom),
            Some((_, old)) if bottom > old => self.truncate(bottom - old),
            _ => {}
        }
        let bottom = self.bands.map_or(bottom, |(_, old)| old.max(bottom));
        self.bands = Some((top, bottom));

        let end = h - bottom;
        let stride = self.w as usize * 4;
        self.note_strip(frame, s, top, end);
        self.canvas.extend_from_slice(&frame.data[(end - s) * stride..end * stride]);
        self.rows += s as u32;
        self.last = frame.clone();
        self.last_sig = sig;
        self.last_offset = Some(s);
        Step::Added(s as u32)
    }

    /// Record which right-edge columns did not shift by `s` along with everything else.
    fn note_strip(&mut self, frame: &Image, s: usize, top: usize, end: usize) {
        let strip = self.strip_bad.len();
        if strip == 0 || end <= top + s {
            return;
        }
        let w = self.w as usize;
        let rows = end - s - top;
        let allowed = (rows / 100).max(2);
        for (i, bad) in self.strip_bad.iter_mut().enumerate() {
            let x = (w - strip + i) * 4;
            let mismatched = (top..end - s)
                .filter(|&y| frame.data[y * w * 4 + x..y * w * 4 + x + 3] != self.last.data[(y + s) * w * 4 + x..(y + s) * w * 4 + x + 3])
                .count();
            if mismatched > allowed {
                *bad += 1;
            }
        }
        self.steps += 1;
    }

    /// Number of columns to drop from the right: the scrollbar, if one was inside the frame.
    fn scrollbar_width(&self) -> usize {
        if self.steps < 2 {
            return 0;
        }
        // A scrollbar is a strip that runs to the edge, so cut from its leftmost column.
        match self.strip_bad.iter().position(|&bad| bad * 2 >= self.steps) {
            Some(i) => self.strip_bad.len() - i,
            None => 0,
        }
    }

    /// The stitched picture: everything collected, plus the fixed bottom rows of the last frame.
    /// A scrollbar caught at the right edge is trimmed off, since stitching would turn it into
    /// a meaningless column of thumb fragments.
    pub fn finish(mut self) -> Image {
        if let Some((_, bottom)) = self.bands {
            let stride = self.w as usize * 4;
            let from = (self.h as usize - bottom) * stride;
            self.canvas.extend_from_slice(&self.last.data[from..]);
            self.rows += bottom as u32;
        }
        let keep = self.rows.min(self.max_rows.max(self.h));
        self.canvas.truncate(keep as usize * self.w as usize * 4);
        let cut = self.scrollbar_width() as u32;
        let img = Image::from_bgra(self.w, keep, self.canvas);
        if cut > 0 && cut < self.w {
            img.crop(crate::geom::RectI::new(0, 0, (self.w - cut) as i32, keep as i32))
        } else {
            img
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 300;

    /// A deterministic pseudo-random stream, so the tests need no extra crates.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
    }

    fn put(img: &mut Image, x: u32, y: u32, c: [u8; 3]) {
        let i = ((y * img.w + x) * 4) as usize;
        img.data[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
    }

    /// A tall "document": white, with lines of irregular dark dashes like text, separated by
    /// blank rows, plus some fully blank stretches like paragraph gaps.
    fn page(height: u32, seed: u64) -> Image {
        let mut img = Image::filled(W, height, crate::color::Rgba::WHITE);
        let mut rng = Rng(seed);
        let mut y = 6;
        while y + 12 < height {
            if rng.next() % 9 == 0 {
                y += 40; // a blank gap
                continue;
            }
            let len = 60 + rng.next() % 200;
            for row in y..y + 9 {
                let mut x = 12;
                while x < 12 + len && x < W - 30 {
                    if rng.next() % 3 != 0 {
                        let shade = (rng.next() % 90) as u8;
                        put(&mut img, x, row, [shade, shade, shade]);
                    }
                    x += 1;
                }
            }
            y += 16;
        }
        img
    }

    /// What the screen rectangle shows when the page is scrolled to `offset`: an optional fixed
    /// header and footer, the page in between, and a scrollbar thumb that moves with the offset.
    fn viewport(page: &Image, offset: u32, view_h: u32, header: u32, footer: u32) -> Image {
        let mut v = Image::filled(W, view_h, crate::color::Rgba::WHITE);
        let body = view_h - header - footer;
        let strip = page.crop(crate::geom::RectI::new(0, offset as i32, W as i32, body as i32));
        v.blit(&strip, 0, header as i32);
        for y in 0..header {
            for x in 0..W {
                put(&mut v, x, y, [60, 40, 20 + (x % 50) as u8]);
            }
        }
        for y in view_h - footer..view_h {
            for x in 0..W {
                put(&mut v, x, y, [20, 90 + (x % 40) as u8, 60]);
            }
        }
        // Scrollbar thumb in the rightmost columns, at a position that depends on the offset.
        let thumb = header + (offset * body / page.h.max(1)).min(body.saturating_sub(20));
        for y in thumb..(thumb + 20).min(view_h - footer) {
            for x in W - 8..W {
                put(&mut v, x, y, [120, 120, 120]);
            }
        }
        v
    }

    /// Compare ignoring the scrollbar columns, which legitimately differ between frames.
    fn assert_same_content(got: &Image, want: &Image) {
        assert_eq!(got.h, want.h, "height");
        assert!(got.w == W || got.w == W - 8, "width {} is neither full nor scrollbar-trimmed", got.w);
        let n = (W as usize - 20) * 4;
        for y in 0..got.h as usize {
            let a = &got.data[y * got.w as usize * 4..y * got.w as usize * 4 + n];
            let b = &want.data[y * want.w as usize * 4..y * want.w as usize * 4 + n];
            assert!(a == b, "row {y} differs");
        }
    }

    fn run(page: &Image, view_h: u32, header: u32, footer: u32, steps: &[u32]) -> (Image, Vec<Step>) {
        let mut offset = 0;
        let mut st = Stitcher::new(viewport(page, offset, view_h, header, footer), 100_000);
        let mut log = Vec::new();
        for &d in steps {
            offset += d;
            let f = viewport(page, offset, view_h, header, footer);
            let sig = signature(&f);
            log.push(st.push(&f, sig, None));
        }
        (st.finish(), log)
    }

    #[test]
    fn plain_scrolling_reproduces_the_page() {
        let p = page(1400, 1);
        let (out, log) = run(&p, 300, 0, 0, &[100, 100, 100, 100, 100]);
        assert_eq!(log, vec![Step::Added(100); 5]);
        assert_same_content(&out, &p.crop(crate::geom::RectI::new(0, 0, W as i32, 800)));
    }

    #[test]
    fn uneven_steps_are_measured_not_assumed() {
        let p = page(1600, 2);
        let steps = [37, 120, 64, 151, 9];
        let (out, log) = run(&p, 320, 0, 0, &steps);
        assert_eq!(log, steps.iter().map(|&s| Step::Added(s)).collect::<Vec<_>>());
        let total: u32 = steps.iter().sum();
        assert_same_content(&out, &p.crop(crate::geom::RectI::new(0, 0, W as i32, (320 + total) as i32)));
    }

    #[test]
    fn fixed_header_and_footer_are_kept_once() {
        let p = page(1500, 3);
        let (view_h, header, footer) = (360, 48, 30);
        let steps = [90, 90, 90, 90];
        let (out, log) = run(&p, view_h, header, footer, &steps);
        assert!(log.iter().all(|s| matches!(s, Step::Added(90))), "{log:?}");
        // Expected: header, then the page from 0 to (body + scrolled), then the footer.
        let body = view_h - header - footer;
        let scrolled: u32 = steps.iter().sum();
        assert_eq!(out.h, header + body + scrolled + footer);
        let first = viewport(&p, 0, view_h, header, footer);
        let last = viewport(&p, scrolled, view_h, header, footer);
        let mut want = Image::new(W, out.h);
        want.blit(&first.crop(crate::geom::RectI::new(0, 0, W as i32, header as i32)), 0, 0);
        want.blit(&p.crop(crate::geom::RectI::new(0, 0, W as i32, (body + scrolled) as i32)), 0, header as i32);
        want.blit(&last.crop(crate::geom::RectI::new(0, (view_h - footer) as i32, W as i32, footer as i32)), 0, (header + body + scrolled) as i32);
        assert_same_content(&out, &want);
    }

    #[test]
    fn a_frame_that_did_not_move_adds_nothing() {
        let p = page(900, 4);
        let (out, log) = run(&p, 300, 0, 0, &[80, 0, 80, 0]);
        assert_eq!(log, vec![Step::Added(80), Step::Unchanged, Step::Added(80), Step::Unchanged]);
        assert_eq!(out.h, 300 + 160);
    }

    #[test]
    fn a_blinking_caret_does_not_break_the_match() {
        let p = page(1200, 5);
        let mut st = Stitcher::new(viewport(&p, 0, 300, 0, 0), 100_000);
        for (i, offset) in [100u32, 200, 300].into_iter().enumerate() {
            let mut f = viewport(&p, offset, 300, 0, 0);
            if i % 2 == 0 {
                // A caret: a few rows that differ from what scrolled in.
                for y in 140..154 {
                    put(&mut f, 150, y, [0, 0, 255]);
                }
            }
            let sig = signature(&f);
            assert_eq!(st.push(&f, sig, None), Step::Added(100), "step {i}");
        }
        assert_eq!(st.finish().h, 600);
    }

    #[test]
    fn unrelated_content_is_reported_as_lost_and_keeps_what_it_had() {
        let p = page(900, 6);
        let other = page(900, 99);
        let mut st = Stitcher::new(viewport(&p, 0, 300, 0, 0), 100_000);
        let f = viewport(&p, 100, 300, 0, 0);
        assert_eq!(st.push(&f, signature(&f), None), Step::Added(100));
        let alien = viewport(&other, 400, 300, 0, 0);
        assert_eq!(st.push(&alien, signature(&alien), None), Step::Lost);
        assert_eq!(st.finish().h, 400, "the picture so far survives");
    }

    #[test]
    fn a_blank_page_gives_no_false_match() {
        let blank = Image::filled(W, 2000, crate::color::Rgba::WHITE);
        let mut st = Stitcher::new(viewport(&blank, 0, 300, 0, 0), 100_000);
        // Only the scrollbar moved, and that is ignored, so the frame counts as unchanged.
        let f = viewport(&blank, 500, 300, 0, 0);
        assert_eq!(st.push(&f, signature(&f), None), Step::Unchanged);
    }

    #[test]
    fn the_height_limit_is_respected() {
        let p = page(3000, 7);
        let mut st = Stitcher::new(viewport(&p, 0, 300, 0, 0), 700);
        let mut offset = 0;
        while !st.is_full() {
            offset += 100;
            let f = viewport(&p, offset, 300, 0, 0);
            assert_eq!(st.push(&f, signature(&f), None), Step::Added(100));
        }
        assert_eq!(st.height(), 700);
        assert_eq!(st.finish().h, 700);
    }

    #[test]
    fn a_hint_resolves_repeating_content() {
        // Identical rows every 30 px: the content alone cannot say whether it moved 10, 40, 70 or 100.
        let mut p = Image::filled(W, 2400, crate::color::Rgba::WHITE);
        for y in 0..2400u32 {
            if y % 30 < 8 {
                for x in 20..200 {
                    put(&mut p, x, y, [(x % 7 * 30) as u8, 40, 40]);
                }
            }
        }
        // (A move of exactly 90 would look the same as no move at all, so use 100.)
        let mut st = Stitcher::new(viewport(&p, 0, 300, 0, 0), 100_000);
        let f = viewport(&p, 100, 300, 0, 0);
        assert_eq!(st.push(&f, signature(&f), Some(100)), Step::Added(100));
        let f = viewport(&p, 200, 300, 0, 0);
        assert_eq!(st.push(&f, signature(&f), None), Step::Added(100), "the previous distance is the default expectation");

        // Without any expectation the smallest distance that fits is taken, which is the
        // documented limit of what can be known about content that repeats exactly.
        let mut st = Stitcher::new(viewport(&p, 0, 300, 0, 0), 100_000);
        let f = viewport(&p, 100, 300, 0, 0);
        assert_eq!(st.push(&f, signature(&f), None), Step::Added(10));
    }

    #[test]
    fn a_scrollbar_inside_the_frame_is_trimmed_off() {
        // The test viewport draws a scrollbar thumb in its last 8 columns.
        let p = page(1400, 11);
        let (out, _) = run(&p, 300, 0, 0, &[100, 100, 100, 100, 100, 100]);
        assert_eq!(out.w, W - 8, "exactly the scrollbar columns go");
        assert_eq!(out.h, 900);
    }

    #[test]
    fn content_that_reaches_the_right_edge_is_not_trimmed() {
        // Same page, but with ink in the edge columns that scrolls like everything else.
        let mut p = page(1400, 12);
        for y in (0..1400).step_by(7) {
            for x in W - 12..W {
                put(&mut p, x, y, [10, 10, 200]);
            }
        }
        let frame = |offset: u32| p.crop(crate::geom::RectI::new(0, offset as i32, W as i32, 300));
        let mut st = Stitcher::new(frame(0), 100_000);
        for offset in [100u32, 200, 300, 400] {
            let f = frame(offset);
            assert_eq!(st.push(&f, signature(&f), None), Step::Added(100));
        }
        let out = st.finish();
        assert_eq!((out.w, out.h), (W, 700));
        assert!(out.data == p.crop(crate::geom::RectI::new(0, 0, W as i32, 700)).data);
    }

    #[test]
    fn a_single_frame_is_returned_untouched() {
        let p = page(600, 8);
        let first = viewport(&p, 0, 300, 20, 20);
        let st = Stitcher::new(first.clone(), 100_000);
        assert_eq!(st.height(), 300);
        assert!(st.finish().data == first.data);
    }
}
