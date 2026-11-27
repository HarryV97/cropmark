//! Screen capture and the desktop geometry that goes with it.

use super::util::{rect_from, Surface};
use cropmark::geom::RectI;
use cropmark::image::Image;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, EnumDisplayMonitors, GetDC, GetMonitorInfoW, MonitorFromPoint, ReleaseDC, CAPTUREBLT, HDC, HMONITOR,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetCursorPos, GetSystemMetrics, GetWindowRect, IsIconic, IsWindowVisible, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
const DWMWA_CLOAKED: u32 = 14;

pub struct Shot {
    pub img: Image,
    /// Screen coordinates of the image's top-left pixel (the virtual desktop origin).
    pub origin: (i32, i32),
}

impl Shot {
    /// Convert a rectangle in screen coordinates to image coordinates.
    pub fn to_image(&self, r: RectI) -> RectI {
        r.translate(-self.origin.0, -self.origin.1)
    }

    pub fn to_screen(&self, r: RectI) -> RectI {
        r.translate(self.origin.0, self.origin.1)
    }
}

/// Grab every monitor in one image.
pub fn virtual_screen() -> Option<Shot> {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        let mut surf = Surface::new(w, h)?;
        let screen = GetDC(null_mut());
        let ok = BitBlt(surf.hdc, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT);
        ReleaseDC(null_mut(), screen);
        if ok == 0 {
            return None;
        }
        let mut data = surf.pixels().to_vec();
        // GDI leaves the fourth byte undefined; the rest of the pipeline treats it as alpha.
        for p in data.chunks_exact_mut(4) {
            p[3] = 255;
        }
        Some(Shot { img: Image::from_bgra(w as u32, h as u32, data), origin: (x, y) })
    }
}

/// Grab one rectangle of the screen (screen coordinates). Used for scrolling capture, which
/// looks at the same area many times a second and has no use for the rest of the desktop.
pub fn region(r: RectI) -> Option<Image> {
    if r.is_empty() {
        return None;
    }
    unsafe {
        let mut surf = Surface::new(r.w, r.h)?;
        let screen = GetDC(null_mut());
        let ok = BitBlt(surf.hdc, 0, 0, r.w, r.h, screen, r.x, r.y, SRCCOPY | CAPTUREBLT);
        ReleaseDC(null_mut(), screen);
        if ok == 0 {
            return None;
        }
        let mut data = surf.pixels().to_vec();
        for p in data.chunks_exact_mut(4) {
            p[3] = 255;
        }
        Some(Image::from_bgra(r.w as u32, r.h as u32, data))
    }
}

unsafe extern "system" fn monitor_cb(_mon: HMONITOR, _hdc: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
    let out = &mut *(data as *mut Vec<RectI>);
    out.push(rect_from(&*rect));
    1
}

/// Monitor rectangles in screen coordinates.
pub fn monitors() -> Vec<RectI> {
    let mut out: Vec<RectI> = Vec::new();
    unsafe {
        EnumDisplayMonitors(null_mut(), null(), Some(monitor_cb), &mut out as *mut _ as LPARAM);
    }
    out
}

pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

pub struct MonitorInfo {
    pub rect: RectI,
    pub work: RectI,
    pub scale: f32,
    pub dpi: u32,
}

/// The monitor nearest to a screen point.
pub fn monitor_at(x: i32, y: i32) -> MonitorInfo {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(hmon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) != 0 || dx == 0 {
            dx = 96;
        }
        MonitorInfo { rect: rect_from(&mi.rcMonitor), work: rect_from(&mi.rcWork), scale: dx as f32 / 96.0, dpi: dx }
    }
}

/// The visible bounds of a window, without the invisible resize borders Windows 10+ adds.
pub fn window_rect(hwnd: HWND) -> Option<RectI> {
    unsafe {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as _,
            &mut r as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        );
        if hr != 0 && GetWindowRect(hwnd, &mut r) == 0 {
            return None;
        }
        let r = rect_from(&r);
        if r.is_empty() {
            None
        } else {
            Some(r)
        }
    }
}

struct EnumCtx {
    skip: HWND,
    out: Vec<RectI>,
}

unsafe extern "system" fn window_cb(hwnd: HWND, data: LPARAM) -> BOOL {
    let ctx = &mut *(data as *mut EnumCtx);
    if hwnd == ctx.skip || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return 1;
    }
    // Windows on other virtual desktops and suspended store apps are "cloaked": present but not drawn.
    let mut cloaked: u32 = 0;
    DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as _, &mut cloaked as *mut _ as *mut c_void, 4);
    if cloaked != 0 {
        return 1;
    }
    if let Some(r) = window_rect(hwnd) {
        ctx.out.push(r);
    }
    1
}

/// Visible top-level windows in screen coordinates, topmost first.
pub fn visible_windows(skip: HWND) -> Vec<RectI> {
    let mut ctx = EnumCtx { skip, out: Vec::new() };
    unsafe {
        EnumWindows(Some(window_cb), &mut ctx as *mut _ as LPARAM);
    }
    ctx.out
}
