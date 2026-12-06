//! Opening pictures with the decoders built into Windows (the Windows Imaging Component):
//! JPEG, GIF, BMP, TIFF, ICO, and WebP or HEIC where Windows has those codecs installed.

use crate::encode::decode_png;
use crate::image::{oriented, Image};
use crate::imagefile::{exif_orientation, is_jpeg, is_png, MAX_PIXELS};
use windows::Win32::Foundation::WINCODEC_ERR_COMPONENTNOTFOUND;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};

const UNKNOWN_KIND: &str = "Windows cannot read this kind of picture. WebP and HEIC need the matching image extension from the Microsoft Store.";

/// Read a picture from the bytes of a file, turned upright if it is a photo that asks for it.
pub fn load(bytes: &[u8]) -> Result<Image, String> {
    if is_png(bytes) {
        // Our own decoder: no need to involve Windows for the most common screenshot format.
        return decode_png(bytes);
    }
    let img = decode(bytes)?;
    Ok(if is_jpeg(bytes) { oriented(&img, exif_orientation(bytes)) } else { img })
}

/// Decode with Windows' own decoders. Only the first frame of an animation is taken.
pub fn decode(bytes: &[u8]) -> Result<Image, String> {
    unsafe {
        // Harmless if this thread already set COM up, which the app's main thread has.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let fail = |e: windows::core::Error| {
            if e.code() == WINCODEC_ERR_COMPONENTNOTFOUND {
                UNKNOWN_KIND.to_string()
            } else {
                format!("The picture could not be read ({})", e.message())
            }
        };
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(fail)?;
        let stream = factory.CreateStream().map_err(fail)?;
        stream.InitializeFromMemory(bytes).map_err(fail)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).map_err(fail)?;
        let frame = decoder.GetFrame(0).map_err(fail)?;
        let converter = factory.CreateFormatConverter().map_err(fail)?;
        converter
            .Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .map_err(fail)?;
        let (mut w, mut h) = (0u32, 0u32);
        converter.GetSize(&mut w, &mut h).map_err(fail)?;
        if w == 0 || h == 0 {
            return Err("The picture is empty".into());
        }
        if w as u64 * h as u64 > MAX_PIXELS {
            return Err(format!("The picture is too large to open ({w} × {h} pixels)"));
        }
        let mut data = vec![0u8; w as usize * h as usize * 4];
        converter.CopyPixels(std::ptr::null(), w * 4, &mut data).map_err(fail)?;
        Ok(Image::from_bgra(w, h, data))
    }
}
