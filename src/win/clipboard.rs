//! Clipboard output.
//!
//! An image goes on the clipboard in two formats: a DIB, which every Windows program reads, and
//! PNG, which browsers and chat apps prefer. The DIB is a plain copy and is written immediately.
//! PNG takes real time to encode, so it is promised and only produced if a program asks for it
//! (delayed rendering). That keeps "Esc to copy and close" instant even for a 4K capture.

use super::util::wide;
use cropmark::encode::{encode_png, PngSpeed};
use cropmark::image::Image;
use std::cell::RefCell;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{GlobalFree, HWND};
use windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Threading::Sleep;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;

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

fn dib_bytes(img: &Image) -> Vec<u8> {
    let header_len = std::mem::size_of::<BITMAPINFOHEADER>();
    let row = img.w as usize * 4;
    let mut out = vec![0u8; header_len + row * img.h as usize];
    let mut bih: BITMAPINFOHEADER = unsafe { std::mem::zeroed() };
    bih.biSize = header_len as u32;
    bih.biWidth = img.w as i32;
    bih.biHeight = img.h as i32;
    bih.biPlanes = 1;
    bih.biBitCount = 32;
    bih.biSizeImage = (row * img.h as usize) as u32;
    unsafe {
        std::ptr::copy_nonoverlapping(&bih as *const _ as *const u8, out.as_mut_ptr(), header_len);
    }
    // Clipboard DIBs are bottom-up.
    for y in 0..img.h as usize {
        let src = (img.h as usize - 1 - y) * row;
        let dst = header_len + y * row;
        out[dst..dst + row].copy_from_slice(&img.data[src..src + row]);
    }
    out
}

/// Put `img` on the clipboard. `owner` must be the window that handles [`render_format`].
pub fn set_image(owner: HWND, img: Image) -> bool {
    unsafe {
        if !open(owner) {
            return false;
        }
        // Emptying notifies the previous owner (possibly us), which drops any earlier promise.
        EmptyClipboard();
        let h = global_from(&dib_bytes(&img));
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
