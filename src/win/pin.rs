//! Pinned screenshots: small borderless always-on-top windows that float over everything else.
//! Drag to move, scroll to resize, right-click for a menu, double-click or Esc to dismiss.

use super::util::{drop_state, set_state, state, wide, Surface};
use super::{app, clipboard, default_base_name, plan_save, save_dirs, saver, submit_save};
use cropmark::color::Rgba;
use cropmark::draw::Canvas;
use cropmark::geom::RectI;
use cropmark::image::{blit_scaled, Image};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, BitBlt, EndPaint, InvalidateRect, PAINTSTRUCT, SRCCOPY};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "CropmarkPin";
const M_COPY: usize = 1;
const M_SAVE: usize = 2;
const M_CLOSE: usize = 3;

struct PinState {
    img: Image,
    zoom: f32,
    surf: Option<Surface>,
}

pub unsafe fn register(hinst: HINSTANCE) {
    let class = wide(CLASS);
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.style = CS_DROPSHADOW | CS_DBLCLKS;
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = hinst;
    wc.hCursor = LoadCursorW(null_mut(), IDC_SIZEALL);
    wc.lpszClassName = class.as_ptr();
    RegisterClassExW(&wc);
}

/// Float `img` with its top-left corner at screen position `at`.
pub unsafe fn create(img: Image, at: (i32, i32)) {
    let hinst = app(|a| a.hinst);
    let (w, h) = (img.w as i32, img.h as i32);
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        wide(CLASS).as_ptr(),
        wide("Cropmark pin").as_ptr(),
        WS_POPUP,
        at.0,
        at.1,
        w.max(8),
        h.max(8),
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    set_state(hwnd, PinState { img, zoom: 1.0, surf: None });
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
}

unsafe fn context_menu(hwnd: HWND, x: i32, y: i32) {
    let menu = CreatePopupMenu();
    AppendMenuW(menu, MF_STRING, M_COPY, wide("Copy\tCtrl+C").as_ptr());
    AppendMenuW(menu, MF_STRING, M_SAVE, wide("Save").as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, M_CLOSE, wide("Close\tEsc").as_ptr());
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, x, y, 0, hwnd, null());
    DestroyMenu(menu);
    let img = state::<PinState>(hwnd).and_then(|c| c.try_borrow().ok().map(|s| s.img.clone()));
    match (cmd as usize, img) {
        (M_COPY, Some(img)) => {
            clipboard::set_image(app(|a| a.main), img);
        }
        (M_SAVE, Some(img)) => {
            let (_, paths) = plan_save(&default_base_name(), &std::collections::HashSet::new(), &save_dirs(), "png");
            submit_save(saver::Job { img, paths, reply_to: 0, announce: true });
        }
        (M_CLOSE, _) => {
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(cell) = state::<PinState>(hwnd) else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Ok(mut st) = cell.try_borrow_mut() {
                let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetClientRect(hwnd, &mut rc);
                let (w, h) = (rc.right, rc.bottom);
                if st.surf.as_ref().map_or(true, |s| s.w != w || s.h != h) {
                    st.surf = Surface::new(w, h);
                }
                let st = &mut *st;
                if let Some(surf) = st.surf.as_mut() {
                    let zoom = w as f32 / st.img.w.max(1) as f32;
                    let full = RectI::new(0, 0, w, h);
                    blit_scaled(surf.pixels(), w, h, full, &st.img, st.img.rect(), 0.0, 0.0, zoom);
                    // A hairline edge keeps the pin distinct from whatever is underneath it.
                    Canvas::new(surf.pixels(), w, h).frame(full, 1, Rgba::rgba(0, 0, 0, 110));
                    BitBlt(hdc, 0, 0, w, h, surf.hdc, 0, 0, SRCCOPY);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        // Treat the whole window as a title bar so it can be dragged from anywhere.
        WM_NCHITTEST => HTCAPTION as LRESULT,
        WM_NCLBUTTONDBLCLK => {
            DestroyWindow(hwnd);
            0
        }
        WM_NCRBUTTONUP => {
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            context_menu(hwnd, p.x, p.y);
            0
        }
        WM_MOUSEWHEEL => {
            let notches = ((wp >> 16) & 0xFFFF) as i16 as f32 / WHEEL_DELTA as f32;
            let resized = cell.try_borrow_mut().ok().map(|mut st| {
                st.zoom = (st.zoom * 1.1f32.powf(notches)).clamp(0.1, 8.0);
                ((st.img.w as f32 * st.zoom).round().max(16.0) as i32, (st.img.h as f32 * st.zoom).round().max(16.0) as i32)
            });
            if let Some((nw, nh)) = resized {
                // Grow and shrink around the centre so the pin stays where it was put.
                let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetWindowRect(hwnd, &mut rc);
                let cx = (rc.left + rc.right) / 2;
                let cy = (rc.top + rc.bottom) / 2;
                SetWindowPos(hwnd, null_mut(), cx - nw / 2, cy - nh / 2, nw, nh, SWP_NOZORDER | SWP_NOACTIVATE);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_KEYDOWN => {
            if wp == 0x1B {
                DestroyWindow(hwnd);
            } else if wp == 0x43 && GetKeyState(0x11) < 0 {
                let img = cell.try_borrow().ok().map(|s| s.img.clone());
                if let Some(img) = img {
                    clipboard::set_image(app(|a| a.main), img);
                }
            }
            0
        }
        WM_NCDESTROY => {
            drop_state::<PinState>(hwnd);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
