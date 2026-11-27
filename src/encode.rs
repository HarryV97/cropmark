//! PNG in and out.

use crate::image::Image;
use std::io::Cursor;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PngSpeed {
    /// For the clipboard, where the wait is felt and the bytes are thrown away soon after.
    Fast,
    /// For files on disk.
    Small,
}

pub fn encode_png(img: &Image, speed: PngSpeed) -> Result<Vec<u8>, String> {
    let rgba = img.to_rgba();
    let opaque = rgba.chunks_exact(4).all(|p| p[3] == 255);
    let mut out = Vec::with_capacity(rgba.len() / 4);
    {
        let mut enc = png::Encoder::new(&mut out, img.w, img.h);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(match speed {
            PngSpeed::Fast => png::Compression::Fast,
            PngSpeed::Small => png::Compression::Default,
        });
        if opaque {
            // Screenshots are opaque; dropping the alpha channel makes the file a quarter smaller.
            enc.set_color(png::ColorType::Rgb);
            let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            let mut w = enc.write_header().map_err(|e| e.to_string())?;
            w.write_image_data(&rgb).map_err(|e| e.to_string())?;
        } else {
            enc.set_color(png::ColorType::Rgba);
            let mut w = enc.write_header().map_err(|e| e.to_string())?;
            w.write_image_data(&rgba).map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

pub fn decode_png(bytes: &[u8]) -> Result<Image, String> {
    let mut dec = png::Decoder::new(Cursor::new(bytes));
    // Expand palettes, low bit depths and 16-bit samples so only four 8-bit layouts remain.
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(info.buffer_size());
    let n = info.width as usize * info.height as usize;
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Indexed => return Err("unexpanded palette".into()),
    };
    if rgba.len() != n * 4 {
        return Err("unexpected PNG data size".into());
    }
    Ok(Image::from_rgba(info.width, info.height, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgba;

    #[test]
    fn png_round_trip_opaque() {
        let mut img = Image::filled(5, 3, Rgba::rgb(10, 200, 30));
        img.data[0..4].copy_from_slice(&[1, 2, 3, 255]);
        let bytes = encode_png(&img, PngSpeed::Fast).unwrap();
        let back = decode_png(&bytes).unwrap();
        assert_eq!((back.w, back.h), (5, 3));
        assert_eq!(back.data, img.data);
    }

    #[test]
    fn png_round_trip_keeps_alpha() {
        let mut img = Image::new(2, 2);
        img.data[0..4].copy_from_slice(&[0, 0, 128, 128]);
        let back = decode_png(&encode_png(&img, PngSpeed::Small).unwrap()).unwrap();
        assert_eq!(back.pixel(0, 0).unwrap().a, 128);
        assert_eq!(back.pixel(1, 1).unwrap().a, 0);
    }
}
