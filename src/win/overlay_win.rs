//! The full-desktop window that hosts the area-selection overlay.

use super::util::{drop_state, key_from_vk, lparam_xy, mods, set_state, state, wide, Surface};
use super::{app, capture, finish_capture, notify, scroll_win, start_ocr};
use cropmark::geom::RectI;
use cropmark::input::{Button, Event, Key, Mods};
use cropmark::overlay::{Overlay, OverlayAction, Purpose};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, BitBlt, EndPaint, GetDC, ReleaseDC, PAINTSTRUCT, SRCCOPY};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "CropmarkOverlay";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Drag out a rectangle to capture as a picture.
    Area,
    /// Start in window-picking mode.
    Window,
    /// Drag over text to recognise and copy it.
    Text,
    /// Drag over the part of a window that scrolls, for a scrolling capture.
    Scroll,
}

struct OverlayState {
    ov: Overlay,
    mode: Mode,
    surf: Surface,
    origin: (i32, i32),
    /// Set once the outcome is decided, so the deactivation that follows is not treated as a cancel.
    done: bool,
}

pub unsafe fn register(hinst: HINSTANCE) {
    let class = wide(CLASS);
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = hinst;
    wc.hCursor = LoadCursorW(null_mut(), IDC_CROSS);
    wc.lpszClassName = class.as_ptr();
    RegisterClassExW(&wc);
}

/// Freeze the screen and start a selection.
pub unsafe fn start(mode: Mode) {
    let Some(shot) = capture::virtual_screen() else {
        notify("Capture failed", "Windows refused to hand over the screen contents.");
        return;
    };
    let (hinst, fonts, lens) = app(|a| (a.hinst, a.fonts.clone(), a.settings.area_lens));
    let monitors: Vec<RectI> = capture::monitors().iter().map(|m| shot.to_image(*m)).collect();
    let windows: Vec<RectI> = capture::visible_windows(null_mut()).iter().map(|w| shot.to_image(*w)).collect();
    let (cx, cy) = capture::cursor_pos();
    let scale = capture::monitor_at(cx, cy).scale;
    let (w, h) = (shot.img.w as i32, shot.img.h as i32);
    let Some(mut surf) = Surface::new(w, h) else { return };
    let origin = shot.origin;

    let mut ov = Overlay::new(shot.img, monitors, windows, fonts, scale, lens);
    ov.set_mouse(cx - origin.0, cy - origin.1);
    match mode {
        Mode::Window => {
            ov.handle(Event::KeyDown(Key::Space), Mods::NONE);
        }
        Mode::Text => ov.set_purpose(Purpose::Text),
        Mode::Scroll => ov.set_purpose(Purpose::Scroll),
        Mode::Area => {}
    }
    // Paint before the window exists so it appears fully drawn, with no flash.
    ov.render(surf.pixels());

    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        wide(CLASS).as_ptr(),
        wide("Cropmark capture").as_ptr(),
        WS_POPUP,
        origin.0,
        origin.1,
        w,
        h,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    set_state(hwnd, OverlayState { ov, mode, surf, origin, done: false });
    app(|a| a.overlay = hwnd);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
}

unsafe fn input(hwnd: HWND, cell: &RefCell<OverlayState>, ev: Event) {
    let (action, dirty, src) = {
        let Ok(mut st) = cell.try_borrow_mut() else { return };
        if st.done {
            return;
        }
        let action = st.ov.handle(ev, mods());
        let st = &mut *st;
        let dirty = st.ov.render(st.surf.pixels());
        (action, dirty, st.surf.hdc)
    };
    // Present straight away rather than through WM_PAINT: only the changed strips are copied.
    let hdc = GetDC(hwnd);
    for r in dirty {
        BitBlt(hdc, r.x, r.y, r.w, r.h, src, r.x, r.y, SRCCOPY);
    }
    ReleaseDC(hwnd, hdc);
    finish(hwnd, cell, action);
}

unsafe fn finish(hwnd: HWND, cell: &RefCell<OverlayState>, action: OverlayAction) {
    match action {
        OverlayAction::None => {}
        OverlayAction::MoveCursor(dx, dy) => {
            let (x, y) = capture::cursor_pos();
            SetCursorPos(x + dx, y + dy);
        }
        OverlayAction::Cancel => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.done = true;
            }
            DestroyWindow(hwnd);
        }
        OverlayAction::Select(r) => {
            let picked = match cell.try_borrow_mut() {
                Ok(mut st) => {
                    st.done = true;
                    Some((st.ov.shot().crop(r), r.translate(st.origin.0, st.origin.1), st.mode))
                }
                Err(_) => None,
            };
            // The state is freed with the window, so `cell` must not be touched after this.
            DestroyWindow(hwnd);
            match picked {
                Some((img, _, Mode::Text)) => start_ocr(img),
                Some((_, screen_rect, Mode::Scroll)) => scroll_win::start(screen_rect),
                Some((img, screen_rect, _)) => finish_capture(img, screen_rect, true),
                None => {}
            }
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(cell) = state::<OverlayState>(hwnd) else { return DefWindowProcW(hwnd, msg, wp, lp) };
    let (x, y) = lparam_xy(lp);
    let (fx, fy) = (x as f32, y as f32);
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Ok(st) = cell.try_borrow() {
                let r = ps.rcPaint;
                BitBlt(hdc, r.left, r.top, r.right - r.left, r.bottom - r.top, st.surf.hdc, r.left, r.top, SRCCOPY);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEMOVE => {
            input(hwnd, cell, Event::MouseMove { x: fx, y: fy });
            0
        }
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            input(hwnd, cell, Event::MouseDown { button: Button::Left, x: fx, y: fy });
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            input(hwnd, cell, Event::MouseUp { button: Button::Left, x: fx, y: fy });
            0
        }
        WM_RBUTTONDOWN => {
            input(hwnd, cell, Event::MouseDown { button: Button::Right, x: fx, y: fy });
            0
        }
        WM_KEYDOWN => {
            input(hwnd, cell, Event::KeyDown(key_from_vk(wp as u32)));
            0
        }
        WM_KEYUP => {
            input(hwnd, cell, Event::KeyUp(key_from_vk(wp as u32)));
            0
        }
        WM_ACTIVATE => {
            // Losing focus (Alt+Tab, another window popping up) abandons the capture.
            let cancelled = (wp & 0xFFFF) as u32 == WA_INACTIVE && cell.try_borrow().map(|s| !s.done).unwrap_or(false);
            if cancelled {
                finish(hwnd, cell, OverlayAction::Cancel);
            }
            0
        }
        WM_NCDESTROY => {
            drop_state::<OverlayState>(hwnd);
            app(|a| a.overlay = null_mut());
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
