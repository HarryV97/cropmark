//! Scrolling capture: scroll a window by itself and stitch what goes past into one tall picture.
//!
//! The user has already dragged a rectangle over the part that scrolls. From there a timer
//! drives a small loop: wait until the rectangle stops changing, hand the frame to the
//! stitcher, nudge the mouse wheel, repeat. It ends when the content stops moving (the bottom
//! of the page), when the length limit is reached, or when the user presses Esc or clicks the
//! status pill.
//!
//! Two windows are shown while it runs, and neither may end up in the picture: a thin frame
//! that lies entirely outside the rectangle, and a status pill that is placed clear of it.

use super::util::{drop_state, set_state, state, wide, Surface};
use super::{app, capture, finish_capture, toast_win};
use cropmark::color::Rgba;
use cropmark::draw::Canvas;
use cropmark::geom::RectI;
use cropmark::stitch::{signature, Step, Stitcher};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CombineRgn, CreateRectRgn, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, EndPaint,
    InvalidateRect, SetWindowRgn, PAINTSTRUCT, RGN_DIFF, SRCCOPY,
};
use windows_sys::Win32::System::Threading::Sleep;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const FRAME_CLASS: &str = "CropmarkScrollFrame";
const PILL_CLASS: &str = "CropmarkScrollPill";
const TIMER_POLL: usize = 1;
const HOTKEY_STOP: i32 = 1;
const VK_ESCAPE: u32 = 0x1B;

/// How often the rectangle is looked at.
const POLL_MS: u32 = 40;
/// Identical looks in a row before the content is considered to have stopped moving.
const SETTLE_POLLS: u32 = 2;
/// Shortest wait after a nudge. Some programs take a moment to start scrolling, and checking
/// sooner would mistake "has not started" for "did not move".
const MIN_WAIT_MS: u32 = 160;
/// Give up waiting for stillness after this long (a video or animation never settles).
const SETTLE_TIMEOUT_MS: u32 = 1500;
/// Nudges in a row that must leave the picture unchanged before it counts as the end of the
/// page. One can go astray; three do not.
const END_AFTER_STILL_NUDGES: u32 = 3;
/// Share of the scrolling area to move per step; the rest is overlap for lining frames up.
const STEP_SHARE: f32 = 0.4;
const FRAME_THICKNESS: i32 = 3;
const SMALLEST_SIDE: i32 = 60;
/// Keeps the window out of screen captures on Windows 10 2004 and later.
const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;
/// Accent colour as a GDI COLORREF (0x00BBGGRR).
const FRAME_COLOR: u32 = 0x00F6_7C2F;

struct Session {
    rect: RectI,
    stitcher: Option<Stitcher>,
    last_whole: Option<u64>,
    still: u32,
    waited: u32,
    no_move: u32,
    lost: u32,
    notches: u32,
    expected: Option<u32>,
    /// Where the cursor was, to put it back afterwards.
    home: (i32, i32),
    /// Where the cursor rests between nudges, so it does not hover over the content.
    park: (i32, i32),
    frame: HWND,
    surf: Option<Surface>,
    scale: f32,
    max_rows: u32,
    finished: bool,
}

enum Next {
    Wait,
    Wheel(u32),
    Finish(Option<&'static str>),
}

pub unsafe fn register(hinst: HINSTANCE) {
    let frame = wide(FRAME_CLASS);
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(DefWindowProcW);
    wc.hInstance = hinst;
    wc.hbrBackground = CreateSolidBrush(FRAME_COLOR);
    wc.lpszClassName = frame.as_ptr();
    RegisterClassExW(&wc);

    let pill = wide(PILL_CLASS);
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = hinst;
    wc.hCursor = LoadCursorW(null_mut(), IDC_HAND);
    wc.lpszClassName = pill.as_ptr();
    RegisterClassExW(&wc);
}

fn pill_text(height: u32) -> String {
    // Thousands separator, because these numbers get long.
    let digits = height.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("Scrolling capture   ·   {grouped} px   ·   Esc or click to finish")
}

/// Begin scrolling and stitching `rect` (screen coordinates).
pub unsafe fn start(rect: RectI) {
    let (hinst, fonts, max_rows, busy) = app(|a| (a.hinst, a.fonts.clone(), a.settings.scroll_max_height, !a.scroll.is_null()));
    if busy {
        return;
    }
    if rect.w < SMALLEST_SIDE || rect.h < SMALLEST_SIDE {
        toast_win::show("That area is too small for a scrolling capture");
        return;
    }
    let home = capture::cursor_pos();
    let centre = (rect.x + rect.w / 2, rect.y + rect.h / 2);
    let mon = capture::monitor_at(centre.0, centre.1);
    let s = mon.scale;

    // Wheel input goes to the window under the cursor, but some programs only scroll when they
    // are also the active window, so bring the one under the rectangle forward.
    let target = GetAncestor(WindowFromPoint(POINT { x: centre.0, y: centre.1 }), GA_ROOT);
    if !target.is_null() {
        SetForegroundWindow(target);
    }

    // The frame: a window whose visible region is only a ring just outside the rectangle.
    let t = (FRAME_THICKNESS as f32 * s).round().max(2.0) as i32;
    let outer = rect.inflate(t);
    let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let frame = CreateWindowExW(
        ex | WS_EX_LAYERED | WS_EX_TRANSPARENT,
        wide(FRAME_CLASS).as_ptr(),
        wide("Cropmark").as_ptr(),
        WS_POPUP,
        outer.x,
        outer.y,
        outer.w,
        outer.h,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if !frame.is_null() {
        SetLayeredWindowAttributes(frame, 0, 255, LWA_ALPHA);
        let ring = CreateRectRgn(0, 0, outer.w, outer.h);
        let hole = CreateRectRgn(t, t, outer.w - t, outer.h - t);
        CombineRgn(ring, ring, hole, RGN_DIFF);
        DeleteObject(hole);
        // The window takes ownership of the region.
        SetWindowRgn(frame, ring, 0);
        SetWindowDisplayAffinity(frame, WDA_EXCLUDEFROMCAPTURE);
        ShowWindow(frame, SW_SHOWNOACTIVATE);
    }

    // The status pill, sized for the longest text it will show and kept clear of the rectangle.
    let px = 13.5 * s;
    let pw = (fonts.measure(&pill_text(88_888), px, false) + 44.0 * s).ceil() as i32;
    let ph = (40.0 * s).round() as i32;
    let gap = (12.0 * s).round() as i32;
    let px_centre = (rect.x + (rect.w - pw) / 2).clamp(mon.work.x, (mon.work.right() - pw).max(mon.work.x));
    let (pill_x, pill_y) = if rect.bottom() + gap + ph <= mon.work.bottom() {
        (px_centre, rect.bottom() + gap)
    } else if rect.y - gap - ph >= mon.work.y {
        (px_centre, rect.y - gap - ph)
    } else if rect.right() + gap + pw <= mon.work.right() {
        (rect.right() + gap, rect.y + gap)
    } else if rect.x - gap - pw >= mon.work.x {
        (rect.x - gap - pw, rect.y + gap)
    } else {
        // No room anywhere outside: sit inside and rely on being excluded from capture.
        (px_centre, rect.bottom() - gap - ph)
    };
    let pill = CreateWindowExW(ex, wide(PILL_CLASS).as_ptr(), wide("Cropmark").as_ptr(), WS_POPUP, pill_x, pill_y, pw, ph, null_mut(), null_mut(), hinst, null());
    if pill.is_null() {
        if !frame.is_null() {
            DestroyWindow(frame);
        }
        return;
    }
    let radius = (20.0 * s) as i32;
    SetWindowRgn(pill, CreateRoundRectRgn(0, 0, pw + 1, ph + 1, radius, radius), 0);
    SetWindowDisplayAffinity(pill, WDA_EXCLUDEFROMCAPTURE);
    set_state(
        pill,
        Session {
            rect,
            stitcher: None,
            last_whole: None,
            still: 0,
            waited: 0,
            no_move: 0,
            lost: 0,
            notches: 1,
            expected: None,
            home,
            park: (pill_x + pw / 2, pill_y + ph / 2),
            frame,
            surf: None,
            scale: s,
            max_rows,
            finished: false,
        },
    );
    app(|a| a.scroll = pill);
    ShowWindow(pill, SW_SHOWNOACTIVATE);
    // Esc belongs to the capture while it runs; the program being scrolled has the keyboard.
    RegisterHotKey(pill, HOTKEY_STOP, 0, VK_ESCAPE);
    SetCursorPos(pill_x + pw / 2, pill_y + ph / 2);
    SetTimer(pill, TIMER_POLL, POLL_MS, None);
}

/// Roll the wheel `notches` steps down over the middle of the rectangle.
///
/// The pointer move and the wheel turn go into the input stream together, as one batch.
/// Windows sends a wheel turn to whatever is under the pointer at the moment it handles that
/// event, so moving the pointer with a separate call and then injecting the wheel leaves a gap
/// in which the wheel can land on the wrong window and the step is silently lost.
unsafe fn nudge(rect: RectI, notches: u32, park: (i32, i32)) {
    let (cx, cy) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
    // Absolute pointer coordinates are given on a 0..65535 scale across the whole desktop.
    let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
    let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2), GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2));
    let mut inputs: [INPUT; 2] = std::mem::zeroed();
    inputs[0].r#type = INPUT_MOUSE;
    inputs[0].Anonymous.mi.dx = (((cx - vx) as f64 + 0.5) * 65536.0 / vw as f64) as i32;
    inputs[0].Anonymous.mi.dy = (((cy - vy) as f64 + 0.5) * 65536.0 / vh as f64) as i32;
    inputs[0].Anonymous.mi.dwFlags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    inputs[1].r#type = INPUT_MOUSE;
    inputs[1].Anonymous.mi.dwFlags = MOUSEEVENTF_WHEEL;
    inputs[1].Anonymous.mi.mouseData = (-(WHEEL_DELTA as i32) * notches as i32) as _;
    SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    // Give the program a moment to see the wheel with the pointer still over it, then get the
    // pointer out of the way so nothing in the picture is drawn in its hovered state.
    Sleep(30);
    SetCursorPos(park.0, park.1);
}

unsafe fn tick(hwnd: HWND, cell: &RefCell<Session>) {
    let Some(rect) = cell.try_borrow().ok().filter(|s| !s.finished).map(|s| s.rect) else { return };
    let Some(img) = capture::region(rect) else {
        finish(hwnd, cell, Some("The screen could not be read"));
        return;
    };
    let sig = signature(&img);
    let (next, park) = {
        let Ok(mut st) = cell.try_borrow_mut() else { return };
        if Some(sig.whole) == st.last_whole {
            st.still += 1;
        } else {
            st.still = 0;
            st.last_whole = Some(sig.whole);
        }
        st.waited += POLL_MS;
        let settled = st.still >= SETTLE_POLLS && st.waited >= MIN_WAIT_MS;
        let next = if !settled && st.waited < SETTLE_TIMEOUT_MS {
            Next::Wait
        } else {
            st.still = 0;
            st.waited = 0;
            let st = &mut *st;
            match st.stitcher.as_mut() {
                None => {
                    st.stitcher = Some(Stitcher::new(img, st.max_rows));
                    Next::Wheel(1)
                }
                Some(stitcher) => match stitcher.push(&img, sig, st.expected) {
                    Step::Added(rows) => {
                        st.no_move = 0;
                        st.lost = 0;
                        if stitcher.is_full() {
                            Next::Finish(Some("Scrolling capture reached its length limit"))
                        } else {
                            // Now that one step has been measured, take bigger ones where the
                            // scrolling area is tall enough to still leave plenty of overlap.
                            let per_notch = (rows / st.notches.max(1)).max(1);
                            st.notches = ((stitcher.band_height() as f32 * STEP_SHARE / per_notch as f32) as u32).clamp(1, 4);
                            st.expected = Some(per_notch * st.notches);
                            Next::Wheel(st.notches)
                        }
                    }
                    Step::Unchanged => {
                        st.no_move += 1;
                        // Retry in case a nudge was swallowed; three in a row means the end.
                        if st.no_move >= END_AFTER_STILL_NUDGES {
                            Next::Finish(None)
                        } else {
                            Next::Wheel(st.notches)
                        }
                    }
                    Step::Lost => {
                        st.lost += 1;
                        if st.lost >= 3 {
                            Next::Finish(Some("Scrolling capture stopped: the page changed too much to follow"))
                        } else {
                            Next::Wait
                        }
                    }
                },
            }
        };
        (next, st.park)
    };
    InvalidateRect(hwnd, null(), 0);
    match next {
        Next::Wait => {}
        Next::Wheel(n) => nudge(rect, n, park),
        Next::Finish(note) => finish(hwnd, cell, note),
    }
}

unsafe fn finish(hwnd: HWND, cell: &RefCell<Session>, note: Option<&'static str>) {
    let (stitched, rect, home, frame) = {
        let Ok(mut st) = cell.try_borrow_mut() else { return };
        if st.finished {
            return;
        }
        st.finished = true;
        (st.stitcher.take().map(|s| s.finish()), st.rect, st.home, st.frame)
    };
    KillTimer(hwnd, TIMER_POLL);
    UnregisterHotKey(hwnd, HOTKEY_STOP);
    if !frame.is_null() {
        DestroyWindow(frame);
    }
    // Frees the session, so `cell` is not used past this point.
    DestroyWindow(hwnd);
    SetCursorPos(home.0, home.1);
    match stitched {
        Some(img) => finish_capture(img, rect, false),
        None => toast_win::show("Nothing was captured"),
    }
    if let Some(note) = note {
        toast_win::show(note);
    }
}

unsafe fn paint(hwnd: HWND, cell: &RefCell<Session>) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    if let Ok(mut st) = cell.try_borrow_mut() {
        let mut rc = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        if st.surf.is_none() {
            st.surf = Surface::new(w, h);
        }
        let fonts = app(|a| a.fonts.clone());
        let text = pill_text(st.stitcher.as_ref().map_or(st.rect.h as u32, |s| s.height()));
        let s = st.scale;
        if let Some(surf) = st.surf.as_mut() {
            let px = 13.5 * s;
            let lm = fonts.line_metrics(px, false);
            {
                let mut cv = Canvas::new(surf.pixels(), w, h);
                cv.fill(RectI::new(0, 0, w, h), Rgba::rgb(0x1E, 0x20, 0x25));
                let baseline = (h as f32 - (lm.ascent + lm.descent)) * 0.5 + lm.ascent;
                cv.text(&fonts, 22.0 * s, baseline, &text, px, false, Rgba::rgb(0xF2, 0xF3, 0xF5));
            }
            BitBlt(hdc, 0, 0, w, h, surf.hdc, 0, 0, SRCCOPY);
        }
    }
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(cell) = state::<Session>(hwnd) else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_PAINT => {
            paint(hwnd, cell);
            0
        }
        WM_ERASEBKGND => 1,
        WM_TIMER if wp == TIMER_POLL => {
            tick(hwnd, cell);
            0
        }
        WM_HOTKEY | WM_LBUTTONUP => {
            finish(hwnd, cell, None);
            0
        }
        WM_NCDESTROY => {
            drop_state::<Session>(hwnd);
            app(|a| a.scroll = null_mut());
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
