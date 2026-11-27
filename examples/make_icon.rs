//! Regenerates `assets/cropmark.ico` from the icon drawing code.
//!
//!     cargo run --example make_icon

use cropmark::draw::Canvas;
use cropmark::encode::{encode_png, PngSpeed};
use cropmark::icons::draw_app_icon;
use cropmark::image::Image;

fn render(size: u32) -> Image {
    let mut img = Image::new(size, size);
    draw_app_icon(&mut Canvas::new(&mut img.data, size as i32, size as i32), size as i32);
    img
}

/// Classic icon entry: a 32-bit bottom-up bitmap followed by an (unused) 1-bit mask.
fn bmp_entry(img: &Image) -> Vec<u8> {
    let (w, h) = (img.w as usize, img.h as usize);
    let mut out = Vec::new();
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&((h * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    let rgba = img.to_rgba();
    for y in (0..h).rev() {
        for p in rgba[y * w * 4..(y + 1) * w * 4].chunks_exact(4) {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    let mask_row = (w + 31) / 32 * 4;
    out.resize(out.len() + mask_row * h, 0);
    out
}

fn main() {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
    let entries: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&s| {
            let img = render(s);
            // Only the 256 px entry may be PNG-compressed if old tooling is to read the file.
            (s, if s == 256 { encode_png(&img, PngSpeed::Small).unwrap() } else { bmp_entry(&img) })
        })
        .collect();

    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0]);
    ico.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * entries.len();
    for (size, data) in &entries {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        ico.extend_from_slice(&[dim, dim, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in &entries {
        ico.extend_from_slice(data);
    }
    std::fs::create_dir_all("assets").unwrap();
    std::fs::write("assets/cropmark.ico", &ico).unwrap();
    std::fs::write("assets/cropmark-256.png", encode_png(&render(256), PngSpeed::Small).unwrap()).unwrap();
    println!("wrote assets/cropmark.ico ({} bytes, {} sizes)", ico.len(), entries.len());
}
