//! Image files beyond PNG: choosing a format by extension, writing JPEG, reading the rotation a
//! camera records in a photo, and the device-independent bitmaps the clipboard carries.
//!
//! Decoding JPEG, GIF, TIFF, WebP and so on is left to Windows itself (see `wic.rs`), which
//! already ships those decoders. Everything here is plain Rust so it can be tested anywhere.

use crate::encode::{encode_png, PngSpeed};
use crate::image::Image;

/// Largest picture the editor will take, in pixels. Each pixel costs a few copies of four bytes,
/// so a limit keeps a giant panorama from exhausting memory halfway through opening.
pub const MAX_PIXELS: u64 = 100_000_000;

/// Quality used for JPEG files: visually lossless for screenshots and photos alike.
pub const JPEG_QUALITY: u8 = 92;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
}

impl Format {
    /// The format a file should be written in, judged by its extension. Anything other than a
    /// JPEG extension is written as PNG, which loses nothing.
    pub fn for_extension(ext: &str) -> Format {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => Format::Jpeg,
            _ => Format::Png,
        }
    }

    pub fn for_path(path: &std::path::Path) -> Format {
        Format::for_extension(&path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default())
    }
}

/// The extension an opened file should be saved back with: JPEG stays JPEG (a photo saved as
/// PNG can be ten times the size); everything else becomes PNG.
pub fn save_extension_for(opened: &std::path::Path) -> &'static str {
    match Format::for_path(opened) {
        Format::Jpeg => "jpg",
        Format::Png => "png",
    }
}

pub fn encode(img: &Image, format: Format, speed: PngSpeed) -> Result<Vec<u8>, String> {
    match format {
        Format::Png => encode_png(img, speed),
        Format::Jpeg => encode_jpeg(img, JPEG_QUALITY),
    }
}

/// JPEG has no transparency, so transparent parts are laid onto white first.
pub fn encode_jpeg(img: &Image, quality: u8) -> Result<Vec<u8>, String> {
    if img.w > u16::MAX as u32 || img.h > u16::MAX as u32 {
        return Err(format!("JPEG files cannot be larger than {} pixels a side", u16::MAX));
    }
    // Premultiplied colour over white: colour + (1 - alpha) * white.
    let bgr: Vec<u8> = img.data.chunks_exact(4).flat_map(|p| {
        let rest = 255 - p[3];
        [p[0].saturating_add(rest), p[1].saturating_add(rest), p[2].saturating_add(rest)]
    }).collect();
    let mut out = Vec::with_capacity(bgr.len() / 8);
    let encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    encoder.encode(&bgr, img.w as u16, img.h as u16, jpeg_encoder::ColorType::Bgr).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
}

pub fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// The EXIF orientation of a JPEG (1 to 8), or 1 if it has none. Phone cameras store the
/// picture as the sensor saw it and record here how it must be turned to be upright.
pub fn exif_orientation(bytes: &[u8]) -> u16 {
    jpeg_exif_orientation(bytes).filter(|o| (1..=8).contains(o)).unwrap_or(1)
}

fn jpeg_exif_orientation(b: &[u8]) -> Option<u16> {
    if !is_jpeg(b) {
        return None;
    }
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xFF {
            // Fill byte before a marker.
            i += 1;
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            // End of image, or the compressed data begins: no metadata past this point.
            return None;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if len < 2 || i + 2 + len > b.len() {
            return None;
        }
        let data = &b[i + 4..i + 2 + len];
        if marker == 0xE1 && data.starts_with(b"Exif\0\0") {
            return tiff_orientation(&data[6..]);
        }
        i += 2 + len;
    }
    None
}

/// Look up tag 0x0112 (Orientation) in the first directory of a TIFF structure.
fn tiff_orientation(t: &[u8]) -> Option<u16> {
    let little = match t.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        let s = t.get(o..o + 2)?;
        Some(if little { u16::from_le_bytes([s[0], s[1]]) } else { u16::from_be_bytes([s[0], s[1]]) })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let s = t.get(o..o + 4)?;
        let a = [s[0], s[1], s[2], s[3]];
        Some(if little { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    for n in 0..count.min(512) {
        let e = ifd + 2 + n * 12;
        if u16_at(e)? == 0x0112 {
            // Type 3 is SHORT; a single short sits in the first two bytes of the value field.
            return if u16_at(e + 2)? == 3 { u16_at(e + 8) } else { None };
        }
    }
    None
}

// ---- device-independent bitmaps (the clipboard's picture format) ------------------------------

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

/// A 32-bit bottom-up DIB with a BITMAPINFOHEADER, as every Windows program reads it.
pub fn encode_dib(img: &Image) -> Vec<u8> {
    let row = img.w as usize * 4;
    let mut out = Vec::with_capacity(40 + row * img.h as usize);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(img.w as i32).to_le_bytes());
    out.extend_from_slice(&(img.h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&BI_RGB.to_le_bytes());
    out.extend_from_slice(&((row * img.h as usize) as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    // Bottom-up: the last row of the picture comes first.
    for y in (0..img.h as usize).rev() {
        out.extend_from_slice(&img.data[y * row..(y + 1) * row]);
    }
    out
}

/// Read a DIB (BITMAPINFOHEADER or a later version, 24 or 32 bits per pixel, either row order).
pub fn decode_dib(b: &[u8]) -> Result<Image, String> {
    let bad = || "the picture on the clipboard is in a form Cropmark cannot read".to_string();
    let u32_at = |o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    let header = u32_at(0).ok_or_else(bad)? as usize;
    if header < 40 || header > b.len() {
        return Err(bad());
    }
    let width = u32_at(4).ok_or_else(bad)? as i32;
    let height = u32_at(8).ok_or_else(bad)? as i32;
    let bits = u16::from_le_bytes([b[14], b[15]]);
    let compression = u32_at(16).ok_or_else(bad)?;
    let colors_used = u32_at(32).ok_or_else(bad)? as usize;
    if width <= 0 || height == 0 || !(bits == 24 || bits == 32) {
        return Err(bad());
    }
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    if (w as u64) * (h as u64) > MAX_PIXELS {
        return Err("the picture on the clipboard is too large to open".into());
    }
    // Where each colour lives in a pixel. A 40-byte header followed by BI_BITFIELDS keeps the
    // three masks just after it; later header versions keep them inside.
    let mut masks = [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF];
    let mut start = header;
    match compression {
        BI_RGB => {}
        BI_BITFIELDS if bits == 32 => {
            // Either just after a 40-byte header, or at the same offset inside a longer one.
            for (k, m) in masks.iter_mut().enumerate() {
                *m = u32_at(40 + k * 4).ok_or_else(bad)?;
            }
            if header == 40 {
                start += 12;
            }
        }
        _ => return Err(bad()),
    }
    start += colors_used * 4;
    let shift = |m: u32| -> Result<u32, String> {
        if m == 0 || m.count_ones() != 8 || (m >> m.trailing_zeros()) != 0xFF {
            Err(bad())
        } else {
            Ok(m.trailing_zeros())
        }
    };
    let (rs, gs, bs) = (shift(masks[0])?, shift(masks[1])?, shift(masks[2])?);

    let bpp = bits as usize / 8;
    let stride = (w * bpp + 3) & !3;
    if b.len() < start + stride * h {
        return Err(bad());
    }
    let mut rgba = vec![0u8; w * h * 4];
    let mut alpha_seen = false;
    for y in 0..h {
        // Positive height means the rows are stored bottom-up.
        let src_row = if height > 0 { h - 1 - y } else { y };
        let row = &b[start + src_row * stride..start + src_row * stride + w * bpp];
        for x in 0..w {
            let px = &row[x * bpp..x * bpp + bpp];
            let o = (y * w + x) * 4;
            if bpp == 4 {
                let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                rgba[o] = (v >> rs) as u8;
                rgba[o + 1] = (v >> gs) as u8;
                rgba[o + 2] = (v >> bs) as u8;
                rgba[o + 3] = px[3];
                alpha_seen |= px[3] != 0;
            } else {
                rgba[o] = px[2];
                rgba[o + 1] = px[1];
                rgba[o + 2] = px[0];
                rgba[o + 3] = 255;
            }
        }
    }
    // Most programs leave the fourth byte at zero rather than meaning "fully transparent".
    if bpp == 4 && !alpha_seen {
        for p in rgba.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }
    Ok(Image::from_rgba(w as u32, h as u32, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgba;

    fn sample(w: u32, h: u32) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                img.data[i..i + 4].copy_from_slice(&[(x * 40) as u8, (y * 60) as u8, 200, 255]);
            }
        }
        img
    }

    /// A minimal JPEG prefix carrying only an EXIF block with the given orientation.
    fn jpeg_with_orientation(o: u16, little: bool) -> Vec<u8> {
        let mut tiff = Vec::new();
        let (u16b, u32b): (fn(u16) -> [u8; 2], fn(u32) -> [u8; 4]) =
            if little { (u16::to_le_bytes, u32::to_le_bytes) } else { (u16::to_be_bytes, u32::to_be_bytes) };
        tiff.extend_from_slice(if little { b"II" } else { b"MM" });
        tiff.extend_from_slice(&u16b(42));
        tiff.extend_from_slice(&u32b(8));
        tiff.extend_from_slice(&u16b(2));
        // An unrelated tag first, as cameras write several.
        tiff.extend_from_slice(&u16b(0x010F));
        tiff.extend_from_slice(&u16b(2));
        tiff.extend_from_slice(&u32b(4));
        tiff.extend_from_slice(b"Cam\0");
        tiff.extend_from_slice(&u16b(0x0112));
        tiff.extend_from_slice(&u16b(3));
        tiff.extend_from_slice(&u32b(1));
        tiff.extend_from_slice(&u16b(o));
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&u32b(0));
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut out = vec![0xFF, 0xD8];
        // A JFIF block before the EXIF one, as many files have.
        out.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x07, b'J', b'F', b'I', b'F', 0]);
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
        out
    }

    #[test]
    fn formats_follow_the_extension() {
        assert_eq!(Format::for_extension("JPG"), Format::Jpeg);
        assert_eq!(Format::for_extension(".jpeg"), Format::Jpeg);
        assert_eq!(Format::for_extension("png"), Format::Png);
        assert_eq!(Format::for_extension("webp"), Format::Png, "kinds Cropmark cannot write become PNG");
        assert_eq!(save_extension_for(std::path::Path::new("C:\\Downloads\\photo.JPEG")), "jpg");
        assert_eq!(save_extension_for(std::path::Path::new("C:\\Downloads\\icon.gif")), "png");
    }

    #[test]
    fn the_orientation_is_found_in_either_byte_order() {
        for o in 1..=8 {
            assert_eq!(exif_orientation(&jpeg_with_orientation(o, true)), o);
            assert_eq!(exif_orientation(&jpeg_with_orientation(o, false)), o);
        }
    }

    #[test]
    fn files_without_a_usable_orientation_count_as_upright() {
        assert_eq!(exif_orientation(&jpeg_with_orientation(9, true)), 1, "out of range");
        assert_eq!(exif_orientation(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2, 0xFF, 0xD9]), 1, "no EXIF");
        assert_eq!(exif_orientation(b"\x89PNG\r\n\x1a\n...."), 1, "not a JPEG");
        let mut cut = jpeg_with_orientation(6, true);
        cut.truncate(30);
        assert_eq!(exif_orientation(&cut), 1, "a truncated file must not panic");
        assert_eq!(exif_orientation(&[]), 1);
    }

    #[test]
    fn jpeg_output_is_a_complete_file_without_a_rotation_tag() {
        let img = sample(37, 21);
        let bytes = encode_jpeg(&img, JPEG_QUALITY).unwrap();
        assert!(is_jpeg(&bytes));
        assert_eq!(&bytes[bytes.len() - 2..], &[0xFF, 0xD9]);
        // Pixels are written upright, so the file must not ask for any further turning.
        assert_eq!(exif_orientation(&bytes), 1);
        assert!(encode_jpeg(&Image::new(70_000, 1), 90).is_err());
    }

    #[test]
    fn png_and_jpeg_are_told_apart() {
        let img = sample(4, 4);
        assert!(is_png(&encode(&img, Format::Png, PngSpeed::Fast).unwrap()));
        assert!(is_jpeg(&encode(&img, Format::Jpeg, PngSpeed::Fast).unwrap()));
    }

    #[test]
    fn a_dib_round_trips() {
        let img = sample(7, 5);
        let back = decode_dib(&encode_dib(&img)).unwrap();
        assert_eq!((back.w, back.h), (7, 5));
        assert!(back.data == img.data);
    }

    #[test]
    fn dibs_from_other_programs_are_read() {
        // 24-bit, bottom-up, 3 pixels wide so every row carries padding.
        let mut b = vec![0u8; 40];
        b[0] = 40;
        b[4] = 3;
        b[8] = 2;
        b[12] = 1;
        b[14] = 24;
        let rows: [[u8; 12]; 2] = [
            [0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, 0],       // bottom row: red, green, blue, padding
            [255, 255, 255, 0, 0, 0, 128, 128, 128, 0, 0, 0], // top row: white, black, grey
        ];
        for r in rows {
            b.extend_from_slice(&r);
        }
        let img = decode_dib(&b).unwrap();
        assert_eq!(img.pixel(0, 0), Some(Rgba::WHITE));
        assert_eq!(img.pixel(2, 0), Some(Rgba::rgb(128, 128, 128)));
        assert_eq!(img.pixel(0, 1), Some(Rgba::rgb(255, 0, 0)));
        assert_eq!(img.pixel(2, 1), Some(Rgba::rgb(0, 0, 255)));

        // 32-bit, top-down, with explicit masks after the header and an all-zero fourth byte.
        let mut b = vec![0u8; 40];
        b[0] = 40;
        b[4] = 1;
        b[8..12].copy_from_slice(&(-2i32).to_le_bytes());
        b[12] = 1;
        b[14] = 32;
        b[16] = 3;
        for m in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF] {
            b.extend_from_slice(&m.to_le_bytes());
        }
        b.extend_from_slice(&[10, 20, 30, 0]);
        b.extend_from_slice(&[40, 50, 60, 0]);
        let img = decode_dib(&b).unwrap();
        assert_eq!(img.pixel(0, 0), Some(Rgba::rgb(30, 20, 10)), "top-down: first stored row is the top");
        assert_eq!(img.pixel(0, 1), Some(Rgba::rgb(60, 50, 40)));
    }

    #[test]
    fn unreadable_dibs_are_refused_not_misread() {
        assert!(decode_dib(&[]).is_err());
        let mut b = encode_dib(&sample(4, 4));
        b[14] = 8; // a palette image, which is not supported
        assert!(decode_dib(&b).is_err());
        let mut b = encode_dib(&sample(4, 4));
        b.truncate(60); // pixels missing
        assert!(decode_dib(&b).is_err());
    }
}
