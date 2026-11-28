//! The window that hosts the settings UI and applies what it changes.

use super::editor_win::{set_cursor, DWMWA_USE_IMMERSIVE_DARK_MODE, WM_DPICHANGED, WM_MOUSELEAVE};
use super::util::{drop_state, key_from_vk, lparam_xy, mods, set_state, state, wide, Surface};
use super::{
    app, apply_settings, autostart_enabled, capture, check_updates, default_save_dir_text, do_install, do_uninstall,
    install_state, install_update, open_folder, pick_folder, register_hotkeys, set_autostart, unregister_hotkeys,
    version_text,
};
use cropmark::input::{Button, Event};
use cropmark::settings::{MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};
use cropmark::settings_ui::{SettingsAction, SettingsUi};
use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, BitBlt, EndPaint, InvalidateRect, PAINTSTRUCT, SRCCOPY};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "CropmarkSettings";
/// Fixed-size window: a title bar with close and minimise, no resizing.
const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
const VK_SNAPSHOT: u32 = 0x2C;

struct SettingsState {
    ui: SettingsUi,
    surf: Option<Surface>,
    tracking: bool,
    /// Global hotkeys are unregistered while a shortcut is being recorded.
    suspended: bool,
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

pub unsafe fn open() {
    let (existing, hinst, fonts, settings, errors, update) =
        app(|a| (a.settings_win, a.hinst, a.fonts.clone(), a.settings.clone(), a.hotkey_errors.clone(), a.update.clone()));
    if !existing.is_null() {
        if IsIconic(existing) != 0 {
            ShowWindow(existing, SW_RESTORE);
        }
        SetForegroundWindow(existing);
        return;
    }
    let (cx, cy) = capture::cursor_pos();
    let mon = capture::monitor_at(cx, cy);
    let (cw, ch) = SettingsUi::preferred_size(mon.scale);
    let mut rc = RECT { left: 0, top: 0, right: cw, bottom: ch };
    AdjustWindowRectExForDpi(&mut rc, STYLE, 0, 0, mon.dpi);
    let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
    let x = mon.work.x + (mon.work.w - w) / 2;
    let y = mon.work.y + (mon.work.h - h) / 2;
    let hwnd = CreateWindowExW(0, wide(CLASS).as_ptr(), wide("Cropmark settings").as_ptr(), STYLE, x, y, w, h, null_mut(), null_mut(), hinst, null());
    if hwnd.is_null() {
        return;
    }
    let dark: i32 = 1;
    DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as _, &dark as *const _ as *const c_void, 4);

    let mut ui = SettingsUi::new(settings, autostart_enabled(), default_save_dir_text(), &version_text(), fonts, mon.scale);
    ui.set_hotkey_errors(errors);
    ui.set_update_status(update);
    ui.set_install_state(install_state());
    set_state(hwnd, SettingsState { ui, surf: None, tracking: false, suspended: false });
    app(|a| a.settings_win = hwnd);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
}

/// The update status changed: show it if the window is open.
pub unsafe fn refresh_update() {
    let (hwnd, status) = app(|a| (a.settings_win, a.update.clone()));
    if hwnd.is_null() {
        return;
    }
    if let Some(cell) = state::<SettingsState>(hwnd) {
        if let Ok(mut st) = cell.try_borrow_mut() {
            st.ui.set_update_status(status);
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

/// Ctrl/Alt/Shift/Win as held right now, in the `MOD_*` bits the settings use.
unsafe fn held_modifiers() -> u32 {
    let down = |vk: i32| GetKeyState(vk) < 0;
    let mut m = 0;
    if down(0x11) {
        m |= MOD_CTRL;
    }
    if down(0x12) {
        m |= MOD_ALT;
    }
    if down(0x10) {
        m |= MOD_SHIFT;
    }
    if down(0x5B) || down(0x5C) {
        m |= MOD_WIN;
    }
    m
}

unsafe fn with_ui(hwnd: HWND, cell: &RefCell<SettingsState>, f: impl FnOnce(&mut SettingsUi)) {
    if let Ok(mut st) = cell.try_borrow_mut() {
        f(&mut st.ui);
    }
    InvalidateRect(hwnd, null(), 0);
    run_actions(hwnd, cell);
}

/// Carry out everything the UI asked for. Some actions feed results back into the UI, which
/// can produce more actions, so keep going until it has nothing left to say.
unsafe fn run_actions(hwnd: HWND, cell: &RefCell<SettingsState>) {
    loop {
        let actions = match cell.try_borrow_mut() {
            Ok(mut st) => st.ui.take_actions(),
            Err(_) => return,
        };
        if actions.is_empty() {
            break;
        }
        for action in actions {
            match action {
                SettingsAction::Changed => {
                    let (settings, suspended) = match cell.try_borrow() {
                        Ok(st) => (st.ui.settings.clone(), st.suspended),
                        Err(_) => continue,
                    };
                    let errors = apply_settings(settings, !suspended);
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        st.ui.set_hotkey_errors(errors);
                    }
                }
                SettingsAction::SetAutostart(on) => {
                    set_autostart(on);
                    // Report what the registry says now, which is the truth even if the write failed.
                    let actual = autostart_enabled();
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        st.ui.set_autostart(actual);
                    }
                }
                SettingsAction::PickFolder => {
                    if let Some(path) = pick_folder(hwnd) {
                        if let Ok(mut st) = cell.try_borrow_mut() {
                            st.ui.add_folder(path);
                        }
                    }
                }
                SettingsAction::OpenFolder(path) => open_folder(&path),
                SettingsAction::Recording(on) => {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        st.suspended = on;
                    }
                    if on {
                        // Otherwise pressing an existing shortcut would fire it instead of being recorded.
                        unregister_hotkeys();
                    } else {
                        let (main, hotkeys) = app(|a| (a.main, a.settings.hotkeys.clone()));
                        let errors = register_hotkeys(main, &hotkeys);
                        app(|a| a.hotkey_errors = errors.clone());
                        if let Ok(mut st) = cell.try_borrow_mut() {
                            st.ui.set_hotkey_errors(errors);
                        }
                    }
                }
                SettingsAction::CheckUpdates => check_updates(),
                SettingsAction::InstallUpdate => install_update(),
                // Both of these end with the app quitting, which takes this window with it.
                SettingsAction::Install => {
                    do_install();
                    return;
                }
                SettingsAction::Uninstall => {
                    do_uninstall(hwnd);
                    return;
                }
                SettingsAction::Close => {
                    DestroyWindow(hwnd);
                    return;
                }
            }
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn paint(hwnd: HWND, cell: &RefCell<SettingsState>) {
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
                st.ui.resize(w, h, scale);
                st.ui.render(surf.pixels());
                BitBlt(hdc, 0, 0, w, h, surf.hdc, 0, 0, SRCCOPY);
            }
        }
    }
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(cell) = state::<SettingsState>(hwnd) else { return DefWindowProcW(hwnd, msg, wp, lp) };
    let (x, y) = lparam_xy(lp);
    let (fx, fy) = (x as f32, y as f32);
    let recording = cell.try_borrow().map(|st| st.ui.is_recording()).unwrap_or(false);
    match msg {
        WM_PAINT => {
            paint(hwnd, cell);
            0
        }
        WM_ERASEBKGND => 1,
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
            with_ui(hwnd, cell, |ui| ui.handle(Event::MouseMove { x: fx, y: fy }, mods()));
            0
        }
        WM_MOUSELEAVE => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.tracking = false;
            }
            with_ui(hwnd, cell, |ui| ui.handle(Event::MouseLeave, mods()));
            0
        }
        WM_LBUTTONDOWN => {
            with_ui(hwnd, cell, |ui| ui.handle(Event::MouseDown { button: Button::Left, x: fx, y: fy }, mods()));
            0
        }
        WM_LBUTTONUP => {
            with_ui(hwnd, cell, |ui| ui.handle(Event::MouseUp { button: Button::Left, x: fx, y: fy }, mods()));
            0
        }
        // Alt combinations arrive as "system" key presses; a recorder has to see those too.
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if recording {
                let held = held_modifiers();
                with_ui(hwnd, cell, |ui| {
                    ui.record_key(held, wp as u32);
                });
                0
            } else if msg == WM_KEYDOWN {
                with_ui(hwnd, cell, |ui| ui.handle(Event::KeyDown(key_from_vk(wp as u32)), mods()));
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        // PrintScreen never produces a key-down message, only a key-up.
        WM_KEYUP | WM_SYSKEYUP if recording && wp as u32 == VK_SNAPSHOT => {
            let held = held_modifiers();
            with_ui(hwnd, cell, |ui| {
                ui.record_key(held, VK_SNAPSHOT);
            });
            0
        }
        // Without this, an Alt+letter just recorded would also make Windows beep for a missing menu.
        WM_SYSCHAR if wp != 0x20 => 0,
        WM_ACTIVATE => {
            if (wp & 0xFFFF) as u32 == WA_INACTIVE && recording {
                // Leaving mid-recording must not leave the global hotkeys switched off.
                with_ui(hwnd, cell, |ui| {
                    let page = ui.page();
                    ui.set_page(page);
                });
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SETCURSOR => {
            if (lp & 0xFFFF) as u32 == HTCLIENT {
                if let Ok(st) = cell.try_borrow() {
                    set_cursor(st.ui.cursor());
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DPICHANGED => {
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_NCDESTROY => {
            let suspended = cell.try_borrow().map(|st| st.suspended).unwrap_or(false);
            drop_state::<SettingsState>(hwnd);
            let (main, hotkeys) = app(|a| {
                a.settings_win = null_mut();
                (a.main, a.settings.hotkeys.clone())
            });
            if suspended {
                let errors = register_hotkeys(main, &hotkeys);
                app(|a| a.hotkey_errors = errors);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
