//! A small confirmation that appears near the bottom of the screen for a couple of seconds
//! ("Copied text", "Saved ..."). It never takes focus and clicks pass straight through it.

use super::util::{drop_state, set_state, state, wide, Surface};
use super::{app, capture};
use cropmark::color::Rgba;
use cropmark::draw::Canvas;
use cropmark::geom::RectI;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, BitBlt, CreateRoundRectRgn, EndPaint, SetWindowRgn, PAINTSTRUCT, SRCCOPY};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "CropmarkToast";
const TIMER_HIDE: usize = 1;
const SHOW_MS: u32 = 2400;
const MAX_CHARS: usize = 96;
const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;

struct ToastState {
    surf: Surface,
}

pub unsafe fn register(hinst: HINSTANCE) {
    let class = wide(CLASS);
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = hinst;
    wc.lpszClassName = class.as_ptr();
    RegisterClassExW(&wc);
}

/// One line, short enough to read at a glance.
fn tidy(text: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > MAX_CHARS {
        let cut: String = flat.chars().take(MAX_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        flat
    }
}

/// Take down a confirmation that is still showing, before the screen is captured.
pub unsafe fn dismiss() {
    let hwnd = app(|a| std::mem::replace(&mut a.toast, null_mut()));
    if !hwnd.is_null() {
        DestroyWindow(hwnd);
    }
}

pub unsafe fn show(text: &str) {
    let (hinst, fonts, previous) = app(|a| (a.hinst, a.fonts.clone(), std::mem::replace(&mut a.toast, null_mut())));
    if !previous.is_null() {
        DestroyWindow(previous);
    }
    let text = tidy(text);
    let (cx, cy) = capture::cursor_pos();
    let mon = capture::monitor_at(cx, cy);
    let s = mon.scale;
    let px = 13.5 * s;
    let lm = fonts.line_metrics(px, false);
    let w = (fonts.measure(&text, px, false) + 44.0 * s).ceil() as i32;
    let h = (42.0 * s).round() as i32;
    let Some(mut surf) = Surface::new(w, h) else { return };
    {
        let mut cv = Canvas::new(surf.pixels(), w, h);
        cv.fill(RectI::new(0, 0, w, h), Rgba::rgb(0x1E, 0x20, 0x25));
        cv.frame(RectI::new(0, 0, w, h), 1, Rgba::rgb(0x3A, 0x3D, 0x45));
        let baseline = (h as f32 - (lm.ascent + lm.descent)) * 0.5 + lm.ascent;
        cv.text(&fonts, 22.0 * s, baseline, &text, px, false, Rgba::rgb(0xF2, 0xF3, 0xF5));
    }
    let x = mon.work.x + (mon.work.w - w) / 2;
    let y = mon.work.bottom() - h - (72.0 * s) as i32;
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
        wide(CLASS).as_ptr(),
        wide("Cropmark").as_ptr(),
        WS_POPUP,
        x,
        y,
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
    SetLayeredWindowAttributes(hwnd, 0, 246, LWA_ALPHA);
    // A confirmation must never end up in the next screenshot (Windows 10 2004 and later).
    SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    let radius = (20.0 * s) as i32;
    // The window owns the region once it is set.
    SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, w + 1, h + 1, radius, radius), 0);
    set_state(hwnd, ToastState { surf });
    app(|a| a.toast = hwnd);
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    SetTimer(hwnd, TIMER_HIDE, SHOW_MS, None);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(cell) = state::<ToastState>(hwnd) else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Ok(st) = cell.try_borrow() {
                BitBlt(hdc, 0, 0, st.surf.w, st.surf.h, st.surf.hdc, 0, 0, SRCCOPY);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_TIMER if wp == TIMER_HIDE => {
            DestroyWindow(hwnd);
            0
        }
        WM_NCDESTROY => {
            drop_state::<ToastState>(hwnd);
            app(|a| {
                if a.toast == hwnd {
                    a.toast = null_mut();
                }
            });
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
