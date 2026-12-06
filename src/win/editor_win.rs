//! The window that hosts the editor.

use super::util::{drop_state, key_from_vk, lparam_xy, mods, set_state, state, wide, Surface};
use super::{
    app, capture, clipboard, open_clipboard, open_file, open_file_dialog, pin, plan_save, save_as, save_dirs, save_hint,
    saved_message, saver, start_ocr, submit_save, toast_win, APP_NAME,
};
use cropmark::editor::{Action, Editor};
use cropmark::geom::RectI;
use cropmark::image::Image;
use cropmark::input::{Button, Cursor, Event};
use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, EndPaint, InvalidateRect, ScreenToClient, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "CropmarkEditor";
const TIMER_TICK: usize = 1;
pub const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
pub const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WM_DPICHANGED: u32 = 0x02E0;

struct EditorState {
    ed: Editor,
    surf: Option<Surface>,
    tracking: bool,
    /// First half of a UTF-16 surrogate pair waiting for its partner.
    high_surrogate: Option<u16>,
    /// Where on screen the capture came from, used to place a pinned copy.
    origin: Option<RectI>,
    /// Files this picture has been written to. It may overwrite these, and only these.
    own_paths: HashSet<PathBuf>,
    /// For a picture opened from a file: the folder it came from, where its saves go.
    /// `None` means the screenshot folders.
    save_dir: Option<PathBuf>,
    /// A picture waiting to take this one's place once unsaved edits are dealt with.
    pending: Option<Picture>,
    /// Title last given to the window, to avoid setting it on every mouse move.
    title: String,
}

/// Something to show in the editor.
pub struct Picture {
    pub img: Image,
    /// Screen rectangle a capture came from; places the window and pinned copies.
    pub near: Option<RectI>,
    /// File name without extension.
    pub name: String,
    /// Files it has already been written to (an automatic save of a capture).
    pub saved_to: Vec<PathBuf>,
    /// The file it was opened from, if any. Saves then go next to it, never over it.
    pub opened_from: Option<PathBuf>,
}

impl Picture {
    pub fn capture(img: Image, near: RectI, name: String, saved_to: Vec<PathBuf>) -> Picture {
        Picture { img, near: Some(near), name, saved_to, opened_from: None }
    }

    pub fn file(img: Image, path: PathBuf) -> Picture {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Picture { img, near: None, name, saved_to: Vec::new(), opened_from: Some(path) }
    }

    pub fn pasted(img: Image, name: String) -> Picture {
        Picture { img, near: None, name, saved_to: Vec::new(), opened_from: None }
    }
}

pub unsafe fn register(hinst: HINSTANCE, icon_big: HICON, icon_small: HICON) {
    let class = wide(CLASS);
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = hinst;
    wc.hIcon = icon_big;
    wc.hIconSm = icon_small;
    wc.lpszClassName = class.as_ptr();
    RegisterClassExW(&wc);
}

/// Window rectangle that shows `img` at 100% if the monitor allows, centred on that monitor.
unsafe fn placement(img: &Image, mon: &capture::MonitorInfo) -> (i32, i32, i32, i32) {
    let (cw, ch) = Editor::preferred_size(img.w, img.h, mon.scale);
    let mut rc = RECT { left: 0, top: 0, right: cw, bottom: ch };
    AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, 0, 0, mon.dpi);
    let margin = (24.0 * mon.scale) as i32;
    let w = (rc.right - rc.left).min(mon.work.w - margin);
    let h = (rc.bottom - rc.top).min(mon.work.h - margin);
    (mon.work.x + (mon.work.w - w) / 2, mon.work.y + (mon.work.h - h) / 2, w, h)
}

/// Copy the user's current preferences into an editor.
fn configure(ed: &mut Editor, save_dir: Option<&PathBuf>) {
    let (wheel_zooms, esc_copies, on_close, after_copy) =
        app(|a| (a.settings.wheel_zooms, a.settings.esc_copies, a.settings.on_close_edited, a.settings.after_copy));
    ed.wheel_zooms = wheel_zooms;
    ed.esc_copies = esc_copies;
    ed.on_close = on_close;
    ed.after_copy = after_copy;
    ed.set_save_hint(match save_dir {
        Some(dir) => dir.to_string_lossy().into_owned(),
        None => save_hint(),
    });
}

/// Put `pic` into an editor, replacing whatever it showed.
fn install_picture(st: &mut EditorState, pic: Picture) {
    let save_dir = pic.opened_from.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    st.ed.set_image(pic.img);
    match &pic.opened_from {
        Some(path) => {
            st.ed.set_opened_file(&pic.name);
            st.ed.set_extension(cropmark::imagefile::save_extension_for(path));
        }
        None => st.ed.set_name(pic.name),
    }
    configure(&mut st.ed, save_dir.as_ref());
    if !pic.saved_to.is_empty() {
        st.ed.mark_saved();
    }
    st.origin = pic.near;
    st.own_paths = pic.saved_to.into_iter().collect();
    st.save_dir = save_dir;
    st.pending = None;
}

/// Settings changed while an editor is open.
pub unsafe fn apply_settings(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    if let Some(cell) = state::<EditorState>(hwnd) {
        if let Ok(mut st) = cell.try_borrow_mut() {
            let st = &mut *st;
            configure(&mut st.ed, st.save_dir.as_ref());
        }
    }
}

/// Window position and size for showing `pic`.
unsafe fn place_for(pic: &Picture) -> (i32, i32, i32, i32) {
    let anchor = pic.near.map(|r| (r.x + r.w / 2, r.y + r.h / 2)).unwrap_or_else(capture::cursor_pos);
    placement(&pic.img, &capture::monitor_at(anchor.0, anchor.1))
}

/// Show a picture in the editor, reusing the existing window if there is one.
///
/// If the open picture has unsaved edits, it first gets the same say it would get on closing
/// (asking, saving or dropping them, as the user has chosen); the new picture only loads once
/// that is settled, and not at all if the user decides to keep editing.
pub unsafe fn open(pic: Picture) {
    let (existing, hinst, fonts) = app(|a| (a.editor, a.hinst, a.fonts.clone()));
    if !existing.is_null() {
        if let Some(cell) = state::<EditorState>(existing) {
            match cell.try_borrow_mut() {
                Ok(mut st) => st.pending = Some(pic),
                Err(_) => return,
            }
            // Bring the editor forward first, so a question about unsaved edits is seen.
            if IsIconic(existing) != 0 {
                ShowWindow(existing, SW_RESTORE);
            }
            SetForegroundWindow(existing);
            with_editor(existing, cell, |ed| ed.request_replace());
            return;
        }
    }

    let (x, y, w, h) = place_for(&pic);
    let mon_scale = {
        let anchor = pic.near.map(|r| (r.x + r.w / 2, r.y + r.h / 2)).unwrap_or_else(capture::cursor_pos);
        capture::monitor_at(anchor.0, anchor.1).scale
    };
    let hwnd = CreateWindowExW(
        WS_EX_ACCEPTFILES,
        wide(CLASS).as_ptr(),
        wide(APP_NAME).as_ptr(),
        WS_OVERLAPPEDWINDOW,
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
    // Match the title bar to the dark interface. Harmless where unsupported.
    let dark: i32 = 1;
    DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as _, &dark as *const _ as *const c_void, 4);
    // Pictures dragged in from Explorer or a browser open in the editor.
    DragAcceptFiles(hwnd, 1);

    let mut st = EditorState {
        ed: Editor::new(Image::new(1, 1), fonts, mon_scale),
        surf: None,
        tracking: false,
        high_surrogate: None,
        origin: None,
        own_paths: HashSet::new(),
        save_dir: None,
        pending: None,
        title: String::new(),
    };
    install_picture(&mut st, pic);
    set_state(hwnd, st);
    app(|a| a.editor = hwnd);
    if let Some(cell) = state::<EditorState>(hwnd) {
        sync_title(hwnd, cell);
    }
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    // Make sure typing goes to the editor even when it opens straight after the capture overlay.
    SetFocus(hwnd);
}

/// The editor has settled any unsaved edits: show the picture that was waiting.
unsafe fn load_pending(hwnd: HWND, cell: &RefCell<EditorState>) {
    let place = {
        let Ok(mut st) = cell.try_borrow_mut() else { return };
        let Some(pic) = st.pending.take() else { return };
        let place = place_for(&pic);
        install_picture(&mut st, pic);
        place
    };
    if IsIconic(hwnd) != 0 {
        ShowWindow(hwnd, SW_RESTORE);
    }
    if IsZoomed(hwnd) == 0 {
        let (x, y, w, h) = place;
        SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    InvalidateRect(hwnd, null(), 0);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
}

/// Keep the window title showing the picture's name and whether it has unsaved edits.
unsafe fn sync_title(hwnd: HWND, cell: &RefCell<EditorState>) {
    let changed = match cell.try_borrow_mut() {
        Ok(mut st) => {
            let title = format!("{} - {}", st.ed.title(), APP_NAME);
            if title != st.title {
                st.title = title.clone();
                Some(title)
            } else {
                None
            }
        }
        Err(_) => None,
    };
    if let Some(title) = changed {
        SetWindowTextW(hwnd, wide(&title).as_ptr());
    }
}

unsafe fn paint(hwnd: HWND, cell: &RefCell<EditorState>) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    if let Ok(mut st) = cell.try_borrow_mut() {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        if w > 0 && h > 0 {
            if st.surf.as_ref().map_or(true, |s| s.w != w || s.h != h) {
                st.surf = Surface::new(w, h);
            }
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let st = &mut *st;
            if let Some(surf) = st.surf.as_mut() {
                st.ed.resize(w, h, scale);
                st.ed.render(surf.pixels());
                BitBlt(hdc, 0, 0, w, h, surf.hdc, 0, 0, SRCCOPY);
            }
        }
    }
    EndPaint(hwnd, &ps);
}

/// Run something against the editor, repaint, and carry out whatever it asked for.
unsafe fn with_editor(hwnd: HWND, cell: &RefCell<EditorState>, f: impl FnOnce(&mut Editor)) {
    let actions = {
        let Ok(mut st) = cell.try_borrow_mut() else { return };
        f(&mut st.ed);
        st.ed.take_actions()
    };
    InvalidateRect(hwnd, null(), 0);
    sync_title(hwnd, cell);
    // Closing destroys the window and frees `cell`, so nothing may touch it after this call.
    run_actions(hwnd, cell, actions);
}

unsafe fn feed(hwnd: HWND, cell: &RefCell<EditorState>, ev: Event) {
    let m = mods();
    with_editor(hwnd, cell, |ed| ed.handle(ev, m));
}

unsafe fn show_toast(hwnd: HWND, cell: &RefCell<EditorState>, msg: String) {
    if let Ok(mut st) = cell.try_borrow_mut() {
        st.ed.toast(msg);
        // The toast queues its own timer request; arm the timer here instead.
        st.ed.take_actions();
    }
    SetTimer(hwnd, TIMER_TICK, 1700, None);
    InvalidateRect(hwnd, null(), 0);
}

/// Show a message in the editor from outside (a background save finishing).
pub unsafe fn toast(hwnd: HWND, msg: String) {
    if let Some(cell) = state::<EditorState>(hwnd) {
        show_toast(hwnd, cell, msg);
    }
}

/// A save the editor assumed would work did not: say so and let it ask again on close.
pub unsafe fn save_failed(hwnd: HWND, msg: &str) {
    if let Some(cell) = state::<EditorState>(hwnd) {
        if let Ok(mut st) = cell.try_borrow_mut() {
            st.ed.mark_unsaved();
        }
        show_toast(hwnd, cell, msg.to_string());
        sync_title(hwnd, cell);
    }
}

unsafe fn run_actions(hwnd: HWND, cell: &RefCell<EditorState>, actions: Vec<Action>) {
    if actions.is_empty() {
        return;
    }
    let main = app(|a| a.main);
    let mut close = false;
    let mut minimise = false;
    // If the editor is about to disappear, a message drawn inside it would never be seen.
    let leaving = actions.iter().any(|a| matches!(a, Action::Close | Action::Minimise));
    for action in actions {
        match action {
            Action::Copy(img) => {
                let ok = clipboard::set_image(main, img);
                let msg = if ok { "Copied to clipboard" } else { "The clipboard is busy, try again" };
                if leaving && ok {
                    toast_win::show(msg);
                } else {
                    show_toast(hwnd, cell, msg.into());
                }
                if !ok {
                    // Nothing was copied, so do not take the picture away.
                    return;
                }
            }
            Action::CopyText(text) => {
                clipboard::set_text(main, &text);
            }
            Action::Save { img, name } => {
                let (own, dirs, ext) = match cell.try_borrow() {
                    Ok(st) => (
                        st.own_paths.clone(),
                        st.save_dir.clone().map_or_else(save_dirs, |d| vec![d]),
                        st.ed.extension().to_string(),
                    ),
                    Err(_) => continue,
                };
                let (final_name, paths) = plan_save(&name, &own, &dirs, &ext);
                if let Ok(mut st) = cell.try_borrow_mut() {
                    st.own_paths.extend(paths.iter().cloned());
                    if final_name != name {
                        st.ed.set_name(final_name);
                    }
                }
                // If the editor is about to close, the confirmation appears on screen instead.
                submit_save(saver::Job { img, paths, reply_to: hwnd as isize, announce: true });
            }
            Action::SaveAs { img, name } => {
                let (ext, dir) = cell.try_borrow().map(|st| (st.ed.extension().to_string(), st.save_dir.clone())).unwrap_or_default();
                match save_as(hwnd, &img, &name, &ext, dir) {
                Ok(Some(path)) => {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        st.ed.mark_saved();
                    }
                    show_toast(hwnd, cell, saved_message(&[path]));
                }
                Ok(None) => {}
                Err(e) => show_toast(hwnd, cell, format!("Save failed: {e}")),
                }
            }
            Action::Ocr(img) => {
                show_toast(hwnd, cell, "Reading text…".into());
                start_ocr(img);
            }
            Action::Pin(img, offset) => {
                // Put the pin exactly over the pixels it was cut from; failing that, over the editor.
                let origin = cell.try_borrow().ok().and_then(|st| st.origin);
                let at = match origin {
                    Some(r) => (r.x + offset.0, r.y + offset.1),
                    None => {
                        let mut p = POINT { x: 0, y: 0 };
                        ClientToScreen(hwnd, &mut p);
                        (p.x + 40, p.y + 40)
                    }
                };
                pin::create(img, at);
                close = true;
            }
            Action::Close => close = true,
            Action::Minimise => minimise = true,
            Action::Proceed => load_pending(hwnd, cell),
            // Both end up in `open`, which asks about unsaved edits before replacing anything.
            Action::OpenFile => {
                if let Some(path) = open_file_dialog(hwnd) {
                    open_file(&path);
                }
            }
            Action::OpenClipboard => open_clipboard(),
            Action::Timer(ms) => {
                SetTimer(hwnd, TIMER_TICK, ms, None);
            }
        }
    }
    InvalidateRect(hwnd, null(), 0);
    sync_title(hwnd, cell);
    if close {
        DestroyWindow(hwnd);
    } else if minimise {
        ShowWindow(hwnd, SW_MINIMIZE);
    }
}

unsafe fn system_cursor(c: Cursor) -> HCURSOR {
    LoadCursorW(
        null_mut(),
        match c {
            Cursor::Arrow => IDC_ARROW,
            Cursor::Cross => IDC_CROSS,
            Cursor::Hand => IDC_HAND,
            Cursor::Move => IDC_SIZEALL,
            Cursor::Text => IDC_IBEAM,
            Cursor::SizeNWSE => IDC_SIZENWSE,
            Cursor::SizeNESW => IDC_SIZENESW,
            Cursor::SizeWE => IDC_SIZEWE,
            Cursor::SizeNS => IDC_SIZENS,
        },
    )
}

pub unsafe fn set_cursor(c: Cursor) {
    SetCursor(system_cursor(c));
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(cell) = state::<EditorState>(hwnd) else { return DefWindowProcW(hwnd, msg, wp, lp) };
    let (x, y) = lparam_xy(lp);
    let (fx, fy) = (x as f32, y as f32);
    match msg {
        WM_PAINT => {
            paint(hwnd, cell);
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_DROPFILES => {
            let drop = wp as HDROP;
            let mut buf = [0u16; 1024];
            let n = DragQueryFileW(drop, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
            DragFinish(drop);
            if n > 0 {
                open_file(&PathBuf::from(String::from_utf16_lossy(&buf[..n])));
            }
            0
        }
        WM_CLOSE => {
            // The close button goes through the editor so unsaved edits get their say.
            with_editor(hwnd, cell, |ed| ed.request_close());
            0
        }
        WM_MOUSEMOVE => {
            let need_tracking = cell.try_borrow_mut().map(|mut st| !std::mem::replace(&mut st.tracking, true)).unwrap_or(false);
            if need_tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
            }
            feed(hwnd, cell, Event::MouseMove { x: fx, y: fy });
            0
        }
        WM_MOUSELEAVE => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.tracking = false;
            }
            feed(hwnd, cell, Event::MouseLeave);
            0
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            SetCapture(hwnd);
            let button = match msg {
                WM_LBUTTONDOWN => Button::Left,
                WM_RBUTTONDOWN => Button::Right,
                _ => Button::Middle,
            };
            feed(hwnd, cell, Event::MouseDown { button, x: fx, y: fy });
            0
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            ReleaseCapture();
            let button = match msg {
                WM_LBUTTONUP => Button::Left,
                WM_RBUTTONUP => Button::Right,
                _ => Button::Middle,
            };
            feed(hwnd, cell, Event::MouseUp { button, x: fx, y: fy });
            0
        }
        WM_MOUSEWHEEL => {
            // Wheel messages carry screen coordinates, unlike every other mouse message.
            let delta = ((wp >> 16) & 0xFFFF) as i16 as f32 / WHEEL_DELTA as f32;
            let mut p = POINT { x, y };
            ScreenToClient(hwnd, &mut p);
            feed(hwnd, cell, Event::Wheel { delta, x: p.x as f32, y: p.y as f32 });
            0
        }
        WM_KEYDOWN => {
            feed(hwnd, cell, Event::KeyDown(key_from_vk(wp as u32)));
            0
        }
        WM_KEYUP => {
            feed(hwnd, cell, Event::KeyUp(key_from_vk(wp as u32)));
            0
        }
        WM_CHAR => {
            let unit = wp as u16;
            let ch = match cell.try_borrow_mut() {
                Ok(mut st) => {
                    if (0xD800..0xDC00).contains(&unit) {
                        st.high_surrogate = Some(unit);
                        None
                    } else {
                        let units = match st.high_surrogate.take() {
                            Some(hi) => vec![hi, unit],
                            None => vec![unit],
                        };
                        char::decode_utf16(units).next().and_then(|r| r.ok())
                    }
                }
                Err(_) => None,
            };
            if let Some(c) = ch.filter(|c| !c.is_control()) {
                feed(hwnd, cell, Event::Text(c));
            }
            0
        }
        WM_SETCURSOR => {
            if (lp & 0xFFFF) as u32 == HTCLIENT {
                if let Ok(st) = cell.try_borrow() {
                    set_cursor(st.ed.cursor());
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_TIMER if wp == TIMER_TICK => {
            KillTimer(hwnd, TIMER_TICK);
            if cell.try_borrow_mut().map(|mut st| st.ed.tick()).unwrap_or(false) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_GETMINMAXINFO => {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let (mw, mh) = Editor::min_size(dpi as f32 / 96.0);
            let mut rc = RECT { left: 0, top: 0, right: mw, bottom: mh };
            AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, 0, 0, dpi);
            let info = &mut *(lp as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT { x: rc.right - rc.left, y: rc.bottom - rc.top };
            0
        }
        WM_DPICHANGED => {
            // Windows suggests a rectangle scaled for the monitor the window just moved to.
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_NCDESTROY => {
            drop_state::<EditorState>(hwnd);
            app(|a| a.editor = null_mut());
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
