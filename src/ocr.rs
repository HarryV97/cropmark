//! Text recognition using the recogniser built into Windows 10 and 11 (`Windows.Media.Ocr`).
//! Nothing is bundled or downloaded: it uses the languages installed on the machine.

use crate::image::{upscale_bilinear, Image};
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

const NO_LANGUAGE: &str = "Windows has no text-recognition language installed. Add one under Settings > Time & language > Language & region.";

/// Recognise the text in `img`. Blocks until done, so call it from a worker thread.
/// Lines are joined with line breaks, or with spaces when `keep_line_breaks` is false.
pub fn recognize(img: &Image, keep_line_breaks: bool) -> Result<String, String> {
    if img.w == 0 || img.h == 0 {
        return Ok(String::new());
    }
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| NO_LANGUAGE.to_string())?;
    let max = OcrEngine::MaxImageDimension().unwrap_or(2600).max(64);

    // Screen text is small. Doubling it first makes a marked difference to accuracy.
    let scaled;
    let img = if img.w * 2 <= max && img.h * 2 <= max {
        scaled = upscale_bilinear(img, 2.0);
        &scaled
    } else {
        img
    };
    if img.w > max || img.h > max {
        return Err(format!("That area is too large for text recognition (the limit is {max} pixels a side)."));
    }

    let fail = |e: windows::core::Error| format!("Text recognition failed: {}", e.message());
    let writer = DataWriter::new().map_err(fail)?;
    writer.WriteBytes(&img.data).map_err(fail)?;
    let buffer = writer.DetachBuffer().map_err(fail)?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        img.w as i32,
        img.h as i32,
        BitmapAlphaMode::Premultiplied,
    )
    .map_err(fail)?;
    let result = engine.RecognizeAsync(&bitmap).map_err(fail)?.get().map_err(fail)?;

    let mut lines: Vec<String> = Vec::new();
    for line in result.Lines().map_err(fail)? {
        let text = line.Text().map_err(fail)?.to_string();
        if !text.trim().is_empty() {
            lines.push(text.trim().to_string());
        }
    }
    Ok(lines.join(if keep_line_breaks { "\r\n" } else { " " }))
}
