//! Small Win32 helpers shared by the windows.

use cropmark::geom::RectI;
use cropmark::input::{Key, Mods};
use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWLP_USERDATA};

/// NUL-terminated UTF-16 copy of `s`.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copy `s` into a fixed-size UTF-16 buffer, truncating and always leaving a terminator.
pub fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for u in s.encode_utf16().take(dst.len().saturating_sub(1)) {
        dst[n] = u;
        n += 1;
    }
    dst[n] = 0;
}

pub fn rect_from(r: &RECT) -> RectI {
    RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// Signed client coordinates packed into a mouse message's LPARAM.
pub fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32)
}

pub fn mods() -> Mods {
    unsafe { Mods { ctrl: GetKeyState(0x11) < 0, shift: GetKeyState(0x10) < 0, alt: GetKeyState(0x12) < 0 } }
}

pub fn key_from_vk(vk: u32) -> Key {
    match vk {
        0x1B => Key::Escape,
        0x0D => Key::Enter,
        0x09 => Key::Tab,
        0x20 => Key::Space,
        0x08 => Key::Backspace,
        0x2E => Key::Delete,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x24 => Key::Home,
        0x23 => Key::End,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0xBB | 0x6B => Key::Plus,
        0xBD | 0x6D => Key::Minus,
        0x30..=0x39 | 0x41..=0x5A => Key::Char(vk as u8 as char),
        0x60..=0x69 => Key::Char((b'0' + (vk - 0x60) as u8) as char),
        _ => Key::Other,
    }
}

/// A top-down 32-bit DIB section with a memory DC: the back buffer the core renders into.
pub struct Surface {
    pub hdc: HDC,
    hbmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    pub w: i32,
    pub h: i32,
}

impl Surface {
    pub fn new(w: i32, h: i32) -> Option<Surface> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let screen = GetDC(null_mut());
            let hdc = CreateCompatibleDC(screen);
            ReleaseDC(null_mut(), screen);
            if hdc.is_null() {
                return None;
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            let mut bits: *mut c_void = null_mut();
            let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if hbmp.is_null() || bits.is_null() {
                DeleteDC(hdc);
                return None;
            }
            let old = SelectObject(hdc, hbmp);
            Some(Surface { hdc, hbmp, old, bits: bits as *mut u8, w, h })
        }
    }

    pub fn pixels(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.w as usize * self.h as usize * 4) }
    }

    /// Hand the bitmap to the caller (e.g. to become an icon) and free the rest.
    pub fn into_bitmap(mut self) -> HBITMAP {
        unsafe {
            SelectObject(self.hdc, self.old);
            DeleteDC(self.hdc);
        }
        let b = self.hbmp;
        self.hbmp = null_mut();
        self.hdc = null_mut();
        b
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.hdc.is_null() {
                SelectObject(self.hdc, self.old);
                DeleteDC(self.hdc);
            }
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp);
            }
        }
    }
}

/// Attach heap state to a window. Freed by [`drop_state`] when the window is destroyed.
pub unsafe fn set_state<T>(hwnd: HWND, state: T) {
    let p = Box::into_raw(Box::new(RefCell::new(state)));
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, p as isize);
}

pub unsafe fn state<'a, T>(hwnd: HWND) -> Option<&'a RefCell<T>> {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<T>;
    if p.is_null() {
        None
    } else {
        Some(&*p)
    }
}

pub unsafe fn drop_state<T>(hwnd: HWND) {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RefCell<T>;
    if !p.is_null() {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(p));
    }
}
