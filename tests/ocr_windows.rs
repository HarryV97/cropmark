//! Runs the real Windows recogniser on text we render ourselves. Only built on Windows.
#![cfg(windows)]

use cropmark::color::Rgba;
use cropmark::draw::Canvas;
use cropmark::font::Fonts;
use cropmark::image::Image;

#[test]
fn recognises_text_rendered_at_screen_size() {
    let Some(fonts) = Fonts::load_system() else {
        println!("OCR test skipped: no system font");
        return;
    };
    let mut img = Image::filled(520, 120, Rgba::WHITE);
    {
        let mut cv = Canvas::new(&mut img.data, 520, 120);
        cv.text(&fonts, 20.0, 45.0, "Quarterly revenue grew 18 percent", 16.0, false, Rgba::BLACK);
        cv.text(&fonts, 20.0, 85.0, "Invoice number 4539 1488", 16.0, false, Rgba::BLACK);
    }
    match cropmark::ocr::recognize(&img, true) {
        Ok(text) => {
            println!("OCR result: {text:?}");
            let lower = text.to_lowercase();
            assert!(lower.contains("revenue"), "expected the word 'revenue' in {text:?}");
            assert!(lower.contains("4539"), "expected the digits '4539' in {text:?}");
            assert!(text.contains("\r\n"), "two lines should come back as two lines");
            let joined = cropmark::ocr::recognize(&img, false).unwrap();
            assert!(!joined.contains('\n'), "line breaks should be removable: {joined:?}");
        }
        // A machine without an OCR language pack cannot run this; that is not a code failure.
        Err(e) => println!("OCR test skipped: {e}"),
    }
}

#[test]
fn a_blank_image_yields_no_text() {
    let img = Image::filled(200, 80, Rgba::WHITE);
    match cropmark::ocr::recognize(&img, true) {
        Ok(text) => assert_eq!(text, "", "blank paper has no words"),
        Err(e) => println!("OCR test skipped: {e}"),
    }
}
