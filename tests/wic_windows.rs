//! Opening files with the decoders built into Windows. Only built on Windows.
#![cfg(windows)]

use cropmark::color::Rgba;
use cropmark::image::Image;
use cropmark::imagefile::{encode_dib, encode_jpeg};
use cropmark::wic::load;

/// Left half red, right half blue: flat areas a lossy format keeps close to exact.
fn halves(w: u32, h: u32) -> Image {
    let mut img = Image::filled(w, h, Rgba::rgb(220, 30, 30));
    for y in 0..h {
        for x in w / 2..w {
            let i = ((y * w + x) * 4) as usize;
            img.data[i..i + 4].copy_from_slice(&[200, 40, 30, 255]);
        }
    }
    img
}

fn close(a: Rgba, b: Rgba) -> bool {
    (a.r as i32 - b.r as i32).abs() <= 8 && (a.g as i32 - b.g as i32).abs() <= 8 && (a.b as i32 - b.b as i32).abs() <= 8
}

#[test]
fn a_jpeg_written_by_cropmark_is_read_back_by_windows() {
    let img = halves(64, 32);
    let back = load(&encode_jpeg(&img, 92).unwrap()).expect("Windows should read our JPEG");
    assert_eq!((back.w, back.h), (64, 32));
    assert!(close(back.pixel(8, 16).unwrap(), Rgba::rgb(220, 30, 30)), "{:?}", back.pixel(8, 16));
    assert!(close(back.pixel(56, 16).unwrap(), Rgba::rgb(30, 40, 200)), "{:?}", back.pixel(56, 16));
}

#[test]
fn a_photo_that_asks_to_be_turned_is_opened_upright() {
    // Insert an EXIF block saying "turn 90 degrees clockwise" just after the JPEG's start marker.
    let jpeg = encode_jpeg(&halves(64, 32), 92).unwrap();
    let tiff: Vec<u8> = [
        b"II".as_slice(), &42u16.to_le_bytes(), &8u32.to_le_bytes(), &1u16.to_le_bytes(),
        &0x0112u16.to_le_bytes(), &3u16.to_le_bytes(), &1u32.to_le_bytes(), &6u16.to_le_bytes(), &[0, 0], &0u32.to_le_bytes(),
    ]
    .concat();
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend_from_slice(&tiff);
    let mut file = jpeg[..2].to_vec();
    file.extend_from_slice(&[0xFF, 0xE1]);
    file.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    file.extend_from_slice(&app1);
    file.extend_from_slice(&jpeg[2..]);

    let img = load(&file).expect("Windows should read the JPEG");
    assert_eq!((img.w, img.h), (32, 64), "turned on its side");
    // Turned clockwise, the red left half ends up on top.
    assert!(close(img.pixel(16, 8).unwrap(), Rgba::rgb(220, 30, 30)), "{:?}", img.pixel(16, 8));
    assert!(close(img.pixel(16, 56).unwrap(), Rgba::rgb(30, 40, 200)), "{:?}", img.pixel(16, 56));
}

#[test]
fn a_bmp_file_is_read_exactly() {
    let img = halves(10, 6);
    let dib = encode_dib(&img);
    // A BMP file is a DIB behind a 14-byte file header.
    let mut file = b"BM".to_vec();
    file.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    file.extend_from_slice(&[0, 0, 0, 0]);
    file.extend_from_slice(&(14u32 + 40).to_le_bytes());
    file.extend_from_slice(&dib);
    let back = load(&file).expect("Windows should read the BMP");
    assert_eq!((back.w, back.h), (10, 6));
    assert_eq!(back.pixel(0, 0), img.pixel(0, 0));
    assert_eq!(back.pixel(9, 5), img.pixel(9, 5));
}

#[test]
fn something_that_is_not_a_picture_is_refused_with_a_message() {
    match load(b"This is a text file, not a picture.") {
        Ok(_) => panic!("text was accepted as a picture"),
        Err(e) => assert!(!e.is_empty()),
    }
}
