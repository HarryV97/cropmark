//! The Windows shell: tray icon, global hotkeys, capture, and the windows that host the
//! platform-independent editor and overlay.
//!
//! Re-entrancy rule used throughout: never call a Win32 function that can dispatch messages
//! (DestroyWindow, ShowWindow, menus, dialogs, SendMessage) while a `RefCell` borrow of window or
//! app state is alive. Take what you need out of the borrow first, then act.

mod capture;
mod clipboard;
mod editor_win;
mod overlay_win;
mod pin;
mod util;

use glint::draw::Canvas;
use glint::encode::{decode_png, encode_png, PngSpeed};
use glint::font::Fonts;
use glint::geom::RectI;
use glint::image::Image;
use glint::settings::{parse_hotkey, Hotkeys, Settings};
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use util::{copy_wide, wide, Surface};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{CreateMutexW, Sleep};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Pictures, SHGetKnownFolderPath, ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE,
    NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const APP_NAME: &str = "Glint";
const MAIN_CLASS: &str = "GlintMain";
const MUTEX_NAME: &str = "Local\\GlintSingleInstance";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

const WM_TRAY: u32 = WM_APP + 1;
const WM_RUN_QUEUE: u32 = WM_APP + 2;
const TIMER_DELAY: usize = 1;
const TRAY_ID: u32 = 1;
const MOD_NOREPEAT: u32 = 0x4000;

const M_AREA: usize = 1;
const M_SCREEN: usize = 2;
const M_WINDOW: usize = 3;
const M_REPEAT: usize = 4;
const M_DELAYED: usize = 5;
const M_OPEN: usize = 10;
const M_FOLDER: usize = 20;
const M_SETTINGS: usize = 21;
const M_RELOAD: usize = 22;
const M_AUTOSTART: usize = 23;
const M_QUIT: usize = 99;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// Freeze the screen and let the user drag out a rectangle.
    Area,
    /// Same overlay, starting in window-picking mode.
    PickWindow,
    /// The monitor under the cursor, immediately.
    Screen,
    /// The foreground window, immediately.
    ActiveWindow,
    /// The same rectangle as the last area capture.
    Repeat,
    /// The monitor under the cursor after a countdown.
    Delayed,
}

enum Queued {
    Cmd(Cmd),
    Open(String),
    Quit,
}

pub struct App {
    pub hinst: HINSTANCE,
    pub main: HWND,
    pub settings: Settings,
    pub fonts: Rc<Fonts>,
    pub editor: HWND,
    pub overlay: HWND,
    pub last_area: Option<RectI>,
    queue: Vec<Queued>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` with the app state. Keep the closure short and free of message-dispatching calls.
pub fn app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with(|a| f(a.borrow_mut().as_mut().expect("app state not initialised")))
}

// ---- files and settings -------------------------------------------------------------------

fn config_dir() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into())).join(APP_NAME)
}

fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

fn load_settings() -> Settings {
    match std::fs::read_to_string(settings_path()) {
        Ok(s) => Settings::from_json(&s),
        Err(_) => {
            // First run: write the defaults so there is a file to edit.
            let s = Settings::default();
            let _ = std::fs::create_dir_all(config_dir());
            let _ = std::fs::write(settings_path(), s.to_json());
            s
        }
    }
}

pub fn save_dir() -> PathBuf {
    let custom = app(|a| a.settings.save_folder.trim().to_string());
    if !custom.is_empty() {
        return PathBuf::from(custom);
    }
    unsafe {
        let mut p: *mut u16 = null_mut();
        if SHGetKnownFolderPath(&FOLDERID_Pictures, 0, null_mut(), &mut p) == 0 && !p.is_null() {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            CoTaskMemFree(p as _);
            return PathBuf::from(s).join("Screenshots");
        }
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join("Pictures").join("Screenshots")
}

/// `Glint 2026-11-27 14.03.22.png`: sorts chronologically and is legal on every filesystem.
pub fn default_file_name() -> String {
    unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        format!(
            "{} {:04}-{:02}-{:02} {:02}.{:02}.{:02}.png",
            APP_NAME, t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        )
    }
}

fn write_png(path: &std::path::Path, img: &Image) -> Result<(), String> {
    let bytes = encode_png(img, PngSpeed::Small)?;
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

/// Save into the screenshots folder under a timestamped name, never overwriting.
pub fn save_quick(img: &Image) -> Result<PathBuf, String> {
    let dir = save_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = default_file_name();
    let mut path = dir.join(&name);
    let stem = name.trim_end_matches(".png").to_string();
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} ({n}).png"));
        n += 1;
    }
    write_png(&path, img)?;
    Ok(path)
}

unsafe fn file_dialog(owner: HWND, save: bool) -> Option<PathBuf> {
    let mut file = [0u16; 1024];
    if save {
        copy_wide(&mut file, &default_file_name());
    }
    let filter: Vec<u16> = "PNG image (*.png)\0*.png\0\0".encode_utf16().collect();
    let dir = wide(&save_dir().to_string_lossy());
    let ext = wide("png");
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrInitialDir = dir.as_ptr();
    ofn.lpstrDefExt = ext.as_ptr();
    let ok = if save {
        ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
        GetSaveFileNameW(&mut ofn)
    } else {
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
        GetOpenFileNameW(&mut ofn)
    };
    if ok == 0 {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file[..len])))
}

/// Ask where to save, then write. `Ok(None)` means the user cancelled.
pub unsafe fn save_as(owner: HWND, img: &Image) -> Result<Option<PathBuf>, String> {
    match file_dialog(owner, true) {
        Some(path) => write_png(&path, img).map(|_| Some(path)),
        None => Ok(None),
    }
}

unsafe fn open_file(path: &str) {
    match std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| decode_png(&b)) {
        Ok(img) => editor_win::open(img, None),
        Err(e) => notify("Could not open image", &format!("{path}\n{e}")),
    }
}

// ---- tray ---------------------------------------------------------------------------------

unsafe fn make_icon(size: i32) -> HICON {
    let Some(mut surf) = Surface::new(size, size) else { return null_mut() };
    {
        let px = surf.pixels();
        px.fill(0);
        glint::icons::draw_app_icon(&mut Canvas::new(px, size, size), size);
    }
    let color = surf.into_bitmap();
    let mask = CreateBitmap(size, size, 1, 1, null());
    let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info);
    DeleteObject(color);
    DeleteObject(mask);
    icon
}

unsafe fn tray_data(main: HWND) -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = std::mem::zeroed();
    d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = main;
    d.uID = TRAY_ID;
    d
}

unsafe fn tray_add(main: HWND, icon: HICON) {
    let mut d = tray_data(main);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = icon;
    copy_wide(&mut d.szTip, APP_NAME);
    Shell_NotifyIconW(NIM_ADD, &d);
}

/// Show a notification balloon from the tray icon.
pub fn notify(title: &str, text: &str) {
    unsafe {
        let main = app(|a| a.main);
        let mut d = tray_data(main);
        d.uFlags = NIF_INFO;
        copy_wide(&mut d.szInfoTitle, title);
        copy_wide(&mut d.szInfo, text);
        d.dwInfoFlags = NIIF_INFO;
        Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

unsafe fn show_tray_menu(main: HWND) {
    let (hk, delay) = app(|a| (a.settings.hotkeys.clone(), a.settings.delay_seconds));
    let menu = CreatePopupMenu();
    let add = |id: usize, label: &str, key: &str, flags: u32| {
        let text = if key.trim().is_empty() { label.to_string() } else { format!("{label}\t{key}") };
        AppendMenuW(menu, MF_STRING | flags, id, wide(&text).as_ptr());
    };
    let sep = || {
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    };
    add(M_AREA, "Capture area", &hk.area, 0);
    add(M_SCREEN, "Capture screen", &hk.fullscreen, 0);
    add(M_WINDOW, "Capture window…", &hk.window, 0);
    add(M_REPEAT, "Repeat last area", &hk.repeat_area, 0);
    add(M_DELAYED, &format!("Capture screen in {delay} s"), &hk.delayed_fullscreen, 0);
    sep();
    add(M_OPEN, "Open image…", "", 0);
    add(M_FOLDER, "Open screenshots folder", "", 0);
    sep();
    add(M_SETTINGS, "Edit settings…", "", 0);
    add(M_RELOAD, "Reload settings", "", 0);
    add(M_AUTOSTART, "Start with Windows", "", if autostart_enabled() { MF_CHECKED } else { 0 });
    sep();
    add(M_QUIT, "Quit", "", 0);

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    // A popup menu only dismisses on an outside click if its owner is the foreground window.
    SetForegroundWindow(main);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, main, null());
    PostMessageW(main, WM_NULL, 0, 0);
    DestroyMenu(menu);

    let capture = |c: Cmd| {
        // Give the menu time to fade out so it is not in the picture.
        Sleep(220);
        run_cmd(c);
    };
    match cmd as usize {
        M_AREA => capture(Cmd::Area),
        M_SCREEN => capture(Cmd::Screen),
        M_WINDOW => capture(Cmd::PickWindow),
        M_REPEAT => capture(Cmd::Repeat),
        M_DELAYED => run_cmd(Cmd::Delayed),
        M_OPEN => {
            if let Some(p) = file_dialog(main, false) {
                open_file(&p.to_string_lossy());
            }
        }
        M_FOLDER => {
            let dir = save_dir();
            let _ = std::fs::create_dir_all(&dir);
            shell_open(&dir.to_string_lossy(), "");
        }
        M_SETTINGS => shell_open("notepad.exe", &settings_path().to_string_lossy()),
        M_RELOAD => reload_settings(true),
        M_AUTOSTART => set_autostart(!autostart_enabled()),
        M_QUIT => {
            DestroyWindow(main);
        }
        _ => {}
    }
}

unsafe fn shell_open(file: &str, params: &str) {
    let params_w = wide(&format!("\"{params}\""));
    let p = if params.is_empty() { null() } else { params_w.as_ptr() };
    ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(file).as_ptr(), p, null(), SW_SHOWNORMAL);
}

// ---- hotkeys and autostart ----------------------------------------------------------------

fn hotkey_table(hk: &Hotkeys) -> [(i32, &String, &'static str); 5] {
    [
        (M_AREA as i32, &hk.area, "area"),
        (M_SCREEN as i32, &hk.fullscreen, "fullscreen"),
        (M_WINDOW as i32, &hk.window, "window"),
        (M_REPEAT as i32, &hk.repeat_area, "repeat_area"),
        (M_DELAYED as i32, &hk.delayed_fullscreen, "delayed_fullscreen"),
    ]
}

/// (Re)register every global hotkey. Returns a description of each one that failed.
unsafe fn register_hotkeys(main: HWND, hk: &Hotkeys) -> Vec<String> {
    let mut failed = Vec::new();
    for (id, spec, name) in hotkey_table(hk) {
        UnregisterHotKey(main, id);
        if spec.trim().is_empty() {
            continue;
        }
        match parse_hotkey(spec) {
            Some((mods, vk)) => {
                if RegisterHotKey(main, id, mods | MOD_NOREPEAT, vk) == 0 {
                    failed.push(format!("{spec} is already used by another program"));
                }
            }
            None => failed.push(format!("\"{spec}\" ({name}) is not a valid shortcut")),
        }
    }
    failed
}

unsafe fn reload_settings(announce: bool) {
    let settings = load_settings();
    let main = app(|a| {
        a.settings = settings.clone();
        a.main
    });
    let failed = register_hotkeys(main, &settings.hotkeys);
    if !failed.is_empty() {
        notify("Some shortcuts are unavailable", &failed.join("\n"));
    } else if announce {
        notify(APP_NAME, "Settings reloaded");
    }
}

unsafe fn open_run_key(access: u32) -> Option<HKEY> {
    let mut key: HKEY = null_mut();
    if RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, access, &mut key) == 0 {
        Some(key)
    } else {
        None
    }
}

fn autostart_enabled() -> bool {
    unsafe {
        let Some(key) = open_run_key(KEY_QUERY_VALUE) else { return false };
        let found = RegQueryValueExW(key, wide(APP_NAME).as_ptr(), null(), null_mut(), null_mut(), null_mut()) == 0;
        RegCloseKey(key);
        found
    }
}

fn set_autostart(on: bool) {
    unsafe {
        let Some(key) = open_run_key(KEY_SET_VALUE) else { return };
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let value = wide(&format!("\"{}\"", exe.display()));
                RegSetValueExW(key, wide(APP_NAME).as_ptr(), 0, REG_SZ, value.as_ptr() as *const u8, (value.len() * 2) as u32);
            }
        } else {
            RegDeleteValueW(key, wide(APP_NAME).as_ptr());
        }
        RegCloseKey(key);
    }
}

// ---- capture commands ---------------------------------------------------------------------

pub unsafe fn run_cmd(cmd: Cmd) {
    if !app(|a| a.overlay.is_null()) {
        // A selection is already in progress; a second capture on top of it helps nobody.
        return;
    }
    match cmd {
        Cmd::Area => overlay_win::start(false),
        Cmd::PickWindow => overlay_win::start(true),
        Cmd::Screen => {
            let (x, y) = capture::cursor_pos();
            let mon = capture::monitor_at(x, y).rect;
            grab(mon, false);
        }
        Cmd::ActiveWindow => {
            let fg = GetForegroundWindow();
            let main = app(|a| a.main);
            match (fg != main && !fg.is_null()).then(|| capture::window_rect(fg)).flatten() {
                Some(r) => grab(r, false),
                None => run_cmd(Cmd::Screen),
            }
        }
        Cmd::Repeat => match app(|a| a.last_area) {
            Some(r) => grab(r, true),
            None => overlay_win::start(false),
        },
        Cmd::Delayed => {
            let (main, secs) = app(|a| (a.main, a.settings.delay_seconds.clamp(1, 60)));
            SetTimer(main, TIMER_DELAY, secs * 1000, None);
        }
    }
}

/// Capture a screen-space rectangle right now.
unsafe fn grab(screen_rect: RectI, is_area: bool) {
    let Some(shot) = capture::virtual_screen() else {
        notify("Capture failed", "Windows refused to hand over the screen contents.");
        return;
    };
    let r = shot.to_image(screen_rect).intersect(&shot.img.rect());
    if r.is_empty() {
        return;
    }
    finish_capture(shot.img.crop(r), shot.to_screen(r), is_area);
}

/// A capture is ready: apply the user's after-capture actions.
pub unsafe fn finish_capture(img: Image, screen_rect: RectI, is_area: bool) {
    let (after, main) = app(|a| {
        if is_area {
            a.last_area = Some(screen_rect);
        }
        (a.settings.after_capture.clone(), a.main)
    });
    let mut notes: Vec<String> = Vec::new();
    if after.copy_to_clipboard && clipboard::set_image(main, img.clone()) {
        notes.push("Copied to clipboard".into());
    }
    if after.save_to_folder {
        match save_quick(&img) {
            Ok(p) => notes.push(format!("Saved {}", p.file_name().unwrap_or_default().to_string_lossy())),
            Err(e) => notes.push(format!("Save failed: {e}")),
        }
    }
    if after.open_editor {
        editor_win::open(img, Some(screen_rect));
    } else if !notes.is_empty() {
        notify("Screenshot taken", &notes.join("\n"));
    }
}

// ---- command line and single instance -----------------------------------------------------

fn parse_cli(args: &[String]) -> Option<Queued> {
    let cmd = args.first()?.trim_start_matches('-').to_ascii_lowercase();
    Some(match cmd.as_str() {
        "area" => Queued::Cmd(Cmd::Area),
        "screen" | "fullscreen" => Queued::Cmd(Cmd::Screen),
        "window" => Queued::Cmd(Cmd::PickWindow),
        "active-window" => Queued::Cmd(Cmd::ActiveWindow),
        "repeat" => Queued::Cmd(Cmd::Repeat),
        "delay" | "delayed" => Queued::Cmd(Cmd::Delayed),
        "open" => Queued::Open(args.get(1)?.clone()),
        "quit" | "exit" => Queued::Quit,
        // A bare path (e.g. from "Open with") opens that image.
        _ if std::path::Path::new(&args[0]).is_file() => Queued::Open(args[0].clone()),
        _ => return None,
    })
}

/// Another instance owns the tray icon: hand it our command line and exit.
unsafe fn forward_to_running_instance(args: &[String]) {
    let hwnd = FindWindowW(wide(MAIN_CLASS).as_ptr(), null());
    if hwnd.is_null() {
        return;
    }
    // Launching the app a second time with no arguments is treated as "take a screenshot".
    let text = if args.is_empty() { "area".to_string() } else { args.join("\n") };
    let mut bytes = text.into_bytes();
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    AllowSetForegroundWindow(pid);
    let cds = COPYDATASTRUCT { dwData: 1, cbData: bytes.len() as u32, lpData: bytes.as_mut_ptr() as _ };
    SendMessageW(hwnd, WM_COPYDATA, 0, &cds as *const _ as LPARAM);
}

unsafe fn run_queue(main: HWND) {
    loop {
        let Some(q) = app(|a| if a.queue.is_empty() { None } else { Some(a.queue.remove(0)) }) else { break };
        match q {
            Queued::Cmd(c) => run_cmd(c),
            Queued::Open(path) => open_file(&path),
            Queued::Quit => {
                DestroyWindow(main);
                break;
            }
        }
    }
}

// ---- main window --------------------------------------------------------------------------

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            run_cmd(match wp {
                M_AREA => Cmd::Area,
                M_SCREEN => Cmd::Screen,
                M_WINDOW => Cmd::ActiveWindow,
                M_REPEAT => Cmd::Repeat,
                _ => Cmd::Delayed,
            });
            0
        }
        WM_TRAY => {
            let event = (lp & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                show_tray_menu(hwnd);
            }
            0
        }
        WM_COPYDATA => {
            let cds = &*(lp as *const COPYDATASTRUCT);
            if cds.dwData == 1 && !cds.lpData.is_null() {
                let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                let args: Vec<String> = String::from_utf8_lossy(bytes).split('\n').map(str::to_string).collect();
                if let Some(q) = parse_cli(&args) {
                    app(|a| a.queue.push(q));
                    // The sender is blocked until we return, so do the real work afterwards.
                    PostMessageW(hwnd, WM_RUN_QUEUE, 0, 0);
                }
            }
            1
        }
        WM_RUN_QUEUE => {
            run_queue(hwnd);
            0
        }
        WM_TIMER if wp == TIMER_DELAY => {
            KillTimer(hwnd, TIMER_DELAY);
            run_cmd(Cmd::Screen);
            0
        }
        WM_RENDERFORMAT => {
            clipboard::render_format(wp as u32);
            0
        }
        WM_RENDERALLFORMATS => {
            clipboard::render_all(hwnd);
            0
        }
        WM_DESTROYCLIPBOARD => {
            clipboard::forget();
            0
        }
        WM_DESTROY => {
            Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn install_crash_log() {
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::create_dir_all(config_dir());
        let _ = std::fs::write(config_dir().join("crash.log"), format!("{info}\n"));
    }));
}

pub fn run() {
    unsafe {
        install_crash_log();
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let args: Vec<String> = std::env::args().skip(1).collect();

        let _mutex = CreateMutexW(null(), 0, wide(MUTEX_NAME).as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            forward_to_running_instance(&args);
            return;
        }

        let hinst = GetModuleHandleW(null());
        let Some(fonts) = Fonts::load_system() else {
            MessageBoxW(
                null_mut(),
                wide("No usable system font was found, so Glint cannot draw its interface.").as_ptr(),
                wide(APP_NAME).as_ptr(),
                MB_ICONERROR,
            );
            return;
        };
        let settings = load_settings();
        let icon_small = make_icon(GetSystemMetrics(SM_CXSMICON).max(16));
        let icon_big = make_icon(GetSystemMetrics(SM_CXICON).max(32));

        let class = wide(MAIN_CLASS);
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(main_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc);
        editor_win::register(hinst, icon_big, icon_small);
        overlay_win::register(hinst);
        pin::register(hinst);

        let main = CreateWindowExW(0, class.as_ptr(), wide(APP_NAME).as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null());
        if main.is_null() {
            return;
        }
        let hotkeys = settings.hotkeys.clone();
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hinst,
                main,
                settings,
                fonts: Rc::new(fonts),
                editor: null_mut(),
                overlay: null_mut(),
                last_area: None,
                queue: Vec::new(),
            })
        });

        tray_add(main, icon_small);
        let failed = register_hotkeys(main, &hotkeys);
        if !failed.is_empty() {
            notify("Some shortcuts are unavailable", &failed.join("\n"));
        }

        if let Some(q) = parse_cli(&args) {
            app(|a| a.queue.push(q));
            PostMessageW(main, WM_RUN_QUEUE, 0, 0);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
