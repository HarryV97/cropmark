//! Clipboard output, and reading pictures back in.
//!
//! An image goes on the clipboard in two formats: a DIB, which every Windows program reads, and
//! PNG, which browsers and chat apps prefer. The DIB is a plain copy and is written immediately.
//! PNG takes real time to encode, so it is promised and only produced if a program asks for it
//! (delayed rendering). That keeps "Esc to copy and close" instant even for a 4K capture.

use super::util::wide;
use cropmark::encode::{decode_png, encode_png, PngSpeed};
use cropmark::image::Image;
use cropmark::imagefile::{decode_dib, encode_dib};
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{GlobalFree, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows_sys::Win32::System::Threading::Sleep;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

thread_local! {
    /// The image whose PNG form has been promised to the clipboard.
    static PROMISED: RefCell<Option<Image>> = const { RefCell::new(None) };
}

fn png_format() -> u32 {
    unsafe { RegisterClipboardFormatW(wide("PNG").as_ptr()) }
}

unsafe fn open(owner: HWND) -> bool {
    // Another program may hold the clipboard for a moment; retry briefly rather than fail.
    for _ in 0..10 {
        if OpenClipboard(owner) != 0 {
            return true;
        }
        Sleep(15);
    }
    false
}

/// Allocate a movable global block holding `bytes`. Ownership passes to the clipboard on success.
unsafe fn global_from(bytes: &[u8]) -> *mut std::ffi::c_void {
    let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
    if h.is_null() {
        return null_mut();
    }
    let p = GlobalLock(h) as *mut u8;
    if p.is_null() {
        GlobalFree(h);
        return null_mut();
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
    GlobalUnlock(h);
    h
}

/// Put `img` on the clipboard. `owner` must be the window that handles [`render_format`].
pub fn set_image(owner: HWND, img: Image) -> bool {
    unsafe {
        if !open(owner) {
            return false;
        }
        // Emptying notifies the previous owner (possibly us), which drops any earlier promise.
        EmptyClipboard();
        let h = global_from(&encode_dib(&img));
        let ok = !h.is_null() && !SetClipboardData(CF_DIB, h).is_null();
        if !ok && !h.is_null() {
            GlobalFree(h);
        }
        SetClipboardData(png_format(), null_mut());
        PROMISED.with(|p| *p.borrow_mut() = Some(img));
        CloseClipboard();
        ok
    }
}

pub fn set_text(owner: HWND, text: &str) -> bool {
    unsafe {
        if !open(owner) {
            return false;
        }
        EmptyClipboard();
        let w = wide(text);
        let bytes = std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2);
        let h = global_from(bytes);
        let ok = !h.is_null() && !SetClipboardData(CF_UNICODETEXT, h).is_null();
        if !ok && !h.is_null() {
            GlobalFree(h);
        }
        CloseClipboard();
        ok
    }
}

/// WM_RENDERFORMAT: a program asked for a promised format. The clipboard is already open.
pub fn render_format(format: u32) {
    if format != png_format() {
        return;
    }
    let png = PROMISED.with(|p| p.borrow().as_ref().and_then(|img| encode_png(img, PngSpeed::Fast).ok()));
    if let Some(bytes) = png {
        unsafe {
            let h = global_from(&bytes);
            if !h.is_null() && SetClipboardData(format, h).is_null() {
                GlobalFree(h);
            }
        }
    }
}

/// WM_RENDERALLFORMATS: we are exiting while still owning the clipboard, so make good on the
/// promise now or the PNG would vanish with the process.
pub fn render_all(owner: HWND) {
    unsafe {
        if PROMISED.with(|p| p.borrow().is_some()) && open(owner) {
            render_format(png_format());
            CloseClipboard();
        }
    }
}

/// WM_DESTROYCLIPBOARD: someone else replaced the clipboard contents.
pub fn forget() {
    PROMISED.with(|p| *p.borrow_mut() = None);
}

/// Something on the clipboard that can be opened in the editor.
pub enum Pasted {
    /// A picture, e.g. from a browser's "Copy image".
    Picture(Image),
    /// A file copied in Explorer.
    File(PathBuf),
}

/// Copy the contents of a clipboard handle out while the clipboard is open.
unsafe fn handle_bytes(format: u32) -> Option<Vec<u8>> {
    let h = GetClipboardData(format);
    if h.is_null() {
        return None;
    }
    let p = GlobalLock(h) as *const u8;
    if p.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(p, GlobalSize(h)).to_vec();
    GlobalUnlock(h);
    Some(bytes)
}

/// Read what can be opened from the clipboard. `Ok(None)` means there is nothing suitable.
pub fn read(owner: HWND) -> Result<Option<Pasted>, String> {
    unsafe {
        if !open(owner) {
            return Err("The clipboard is busy, try again".into());
        }
        let result = (|| {
            if IsClipboardFormatAvailable(CF_HDROP) != 0 {
                let h = GetClipboardData(CF_HDROP);
                if !h.is_null() {
                    let mut buf = [0u16; 1024];
                    let n = DragQueryFileW(h as HDROP, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
                    if n > 0 {
                        return Ok(Some(Pasted::File(PathBuf::from(String::from_utf16_lossy(&buf[..n])))));
                    }
                }
            }
            // PNG first: it keeps transparency, which the plain bitmap usually loses.
            let png = png_format();
            if IsClipboardFormatAvailable(png) != 0 {
                if let Some(bytes) = handle_bytes(png) {
                    return decode_png(&bytes).map(|img| Some(Pasted::Picture(img)));
                }
            }
            if IsClipboardFormatAvailable(CF_DIB) != 0 {
                if let Some(bytes) = handle_bytes(CF_DIB) {
                    return decode_dib(&bytes).map(|img| Some(Pasted::Picture(img)));
                }
            }
            Ok(None)
        })();
        CloseClipboard();
        result
    }
}
