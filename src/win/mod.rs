//! The Windows shell: tray icon, global hotkeys, capture, and the windows that host the
//! platform-independent editor, overlay and settings UI.
//!
//! Re-entrancy rule used throughout: never call a Win32 function that can dispatch messages
//! (DestroyWindow, ShowWindow, menus, dialogs, SendMessage) while a `RefCell` borrow of window or
//! app state is alive. Take what you need out of the borrow first, then act.

mod capture;
mod clipboard;
mod editor_win;
mod install;
mod overlay_win;
mod pin;
mod saver;
mod scroll_win;
mod settings_win;
mod toast_win;
mod util;

use cropmark::draw::Canvas;
use cropmark::encode::PngSpeed;
use cropmark::imagefile::{encode, Format};
use cropmark::font::Fonts;
use cropmark::geom::RectI;
use cropmark::image::Image;
use cropmark::settings::{parse_hotkey, HotkeyId, Hotkeys, Settings};
use cropmark::update::{describe, is_newer, parse_manifest, FetchError, Fetched, UpdateInfo, UpdateStatus};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use util::{copy_wide, wide, Surface};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::System::Com::Urlmon::URLDownloadToFileW;
use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};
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
    FOLDERID_Downloads, FOLDERID_Pictures, SHGetKnownFolderPath, ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE,
    NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const APP_NAME: &str = "Cropmark";
const MAIN_CLASS: &str = "CropmarkMain";
/// What the app was called before version 0.3, so an existing install carries over.
const OLD_APP_NAME: &str = "Glint";
const OLD_MAIN_CLASS: &str = "GlintMain";
const MUTEX_NAME: &str = "Local\\CropmarkSingleInstance";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Where the update check looks unless the settings file names another address.
const DEFAULT_UPDATE_URL: &str = "https://github.com/HarryV97/cropmark/releases/latest/download/version.json";
const RELEASES_PAGE: &str = "https://github.com/HarryV97/cropmark/releases/latest";
/// Where the program file of the newest build is published.
const DEFAULT_EXE_URL: &str = "https://github.com/HarryV97/cropmark/releases/latest/download/cropmark.exe";

const WM_TRAY: u32 = WM_APP + 1;
const WM_RUN_QUEUE: u32 = WM_APP + 2;
const WM_SAVE_DONE: u32 = WM_APP + 3;
const WM_OCR_DONE: u32 = WM_APP + 4;
const WM_UPDATE_DONE: u32 = WM_APP + 5;
const WM_UPDATE_READY: u32 = WM_APP + 6;

const TIMER_DELAY: usize = 1;
const TIMER_UPDATE_SOON: usize = 2;
const TIMER_UPDATE_DAILY: usize = 3;
const TIMER_CLEANUP: usize = 4;
const TIMER_HINT: usize = 5;
const TIMER_INSTALL_LIMIT: usize = 6;
/// Longest an update install may take before it is abandoned. The program is under 2 MB.
const INSTALL_TIME_LIMIT_MS: u32 = 3 * 60 * 1000;
const FIRST_UPDATE_CHECK_MS: u32 = 20_000;
const DAY_MS: u32 = 24 * 60 * 60 * 1000;

const TRAY_ID: u32 = 1;
const MOD_NOREPEAT: u32 = 0x4000;

const M_AREA: usize = 1;
const M_SCREEN: usize = 2;
const M_WINDOW: usize = 3;
const M_REPEAT: usize = 4;
const M_DELAYED: usize = 5;
const M_OCR: usize = 6;
const M_SCROLL: usize = 7;
const M_OPEN: usize = 10;
const M_OPEN_CLIPBOARD: usize = 11;
const M_FOLDER: usize = 20;
const M_SETTINGS: usize = 21;
const M_UPDATE: usize = 30;
const M_INSTALL: usize = 31;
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
    /// Drag over some text and copy what it says.
    Ocr,
    /// Drag over a scrolling area and capture all of it.
    Scroll,
}

enum Queued {
    Cmd(Cmd),
    Open(String),
    Settings,
    Install,
    Uninstall,
    /// Something to tell the user once the app is up (after installing or updating itself).
    Note(String),
    Quit,
}

pub struct App {
    pub hinst: HINSTANCE,
    pub main: HWND,
    pub settings: Settings,
    pub fonts: Rc<Fonts>,
    pub editor: HWND,
    pub overlay: HWND,
    pub settings_win: HWND,
    pub toast: HWND,
    /// The status window of a scrolling capture in progress, if any.
    pub scroll: HWND,
    pub last_area: Option<RectI>,
    /// Folder the open dialog was last used in, for this run.
    pub last_open_dir: Option<PathBuf>,
    pub update: UpdateStatus,
    pub hotkey_errors: Vec<(HotkeyId, String)>,
    /// Version and build already announced, so the daily check does not nag about the same one.
    update_announced: Option<(String, u64)>,
    /// The update being downloaded, so it can be offered again if that fails.
    pending_update: Option<UpdateInfo>,
    /// Numbers each install attempt, so a result arriving after a time-out is recognised as stale.
    install_attempt: u64,
    /// Program to start (with arguments) as this one exits: the installed copy after an
    /// install, or the new version after an update.
    relaunch: Option<(PathBuf, Vec<String>)>,
    /// Paths handed to the saver during this run. A queued file does not exist on disk yet, so
    /// name planning has to remember it or two captures in the same second would collide.
    reserved: HashSet<PathBuf>,
    saver: saver::Saver,
    queue: Vec<Queued>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` with the app state. Keep the closure short and free of message-dispatching calls.
pub fn app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with(|a| f(a.borrow_mut().as_mut().expect("app state not initialised")))
}

pub fn version_text() -> String {
    describe(cropmark::VERSION, cropmark::build_number())
}

// ---- settings -----------------------------------------------------------------------------

fn config_dir() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into())).join(APP_NAME)
}

fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

fn store_settings(s: &Settings) {
    let _ = std::fs::create_dir_all(config_dir());
    let _ = std::fs::write(settings_path(), s.to_json());
}

fn load_settings() -> Settings {
    match std::fs::read_to_string(settings_path()) {
        Ok(text) => {
            let (s, upgraded) = Settings::load(&text);
            if upgraded {
                store_settings(&s);
            }
            s
        }
        Err(_) => {
            // Nothing saved under this name yet: adopt the settings of the previous name if any.
            let old = PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into())).join(OLD_APP_NAME).join("settings.json");
            let s = match std::fs::read_to_string(old) {
                Ok(text) => Settings::load(&text).0,
                Err(_) => Settings::default(),
            };
            store_settings(&s);
            s
        }
    }
}

/// Ask a running copy (found by its main window class) to quit, and wait for it to go.
/// Two copies would otherwise fight over the same global shortcuts.
unsafe fn ask_to_quit(main_class: &str) {
    let class = wide(main_class);
    let hwnd = FindWindowW(class.as_ptr(), null());
    if hwnd.is_null() {
        return;
    }
    let mut bytes = b"quit".to_vec();
    let cds = COPYDATASTRUCT { dwData: 1, cbData: bytes.len() as u32, lpData: bytes.as_mut_ptr() as _ };
    SendMessageW(hwnd, WM_COPYDATA, 0, &cds as *const _ as LPARAM);
    for _ in 0..30 {
        if FindWindowW(class.as_ptr(), null()).is_null() {
            break;
        }
        Sleep(100);
    }
    // The window goes first; give the process a moment to finish exiting and release its lock.
    Sleep(150);
}

/// The main window's title carries the version, so that a newer copy started later can tell
/// it is looking at an older one.
fn instance_title() -> String {
    format!("{APP_NAME}|{}|{}", cropmark::VERSION, cropmark::build_number())
}

/// True if the copy that is already running is older than this one. Copies from before 0.5
/// do not say what they are, which makes them older by definition.
unsafe fn running_copy_is_older() -> bool {
    let hwnd = FindWindowW(wide(MAIN_CLASS).as_ptr(), null());
    if hwnd.is_null() {
        return false;
    }
    let mut buf = [0u16; 128];
    let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    let title = String::from_utf16_lossy(&buf[..len]);
    let mut parts = title.split('|').skip(1);
    let (Some(version), Some(build)) = (parts.next(), parts.next().and_then(|b| b.parse::<u64>().ok())) else { return true };
    let me = UpdateInfo { version: cropmark::VERSION.to_string(), build: cropmark::build_number(), ..Default::default() };
    is_newer(version, build, &me)
}

/// "Start with Windows" set up under the previous name would launch the old file: point it here.
unsafe fn adopt_previous_autostart() {
    let Some(key) = open_run_key(KEY_QUERY_VALUE | KEY_SET_VALUE) else { return };
    let old = wide(OLD_APP_NAME);
    let had_old = RegQueryValueExW(key, old.as_ptr(), null(), null_mut(), null_mut(), null_mut()) == 0;
    if had_old {
        RegDeleteValueW(key, old.as_ptr());
    }
    RegCloseKey(key);
    if had_old {
        set_autostart(true);
    }
}

/// Persist and apply new settings. With `register` false the global hotkeys are left alone
/// (they are suspended while a shortcut is being recorded). Returns hotkey registration errors.
pub unsafe fn apply_settings(new: Settings, register: bool) -> Vec<(HotkeyId, String)> {
    store_settings(&new);
    let (main, editor) = app(|a| {
        a.settings = new.clone();
        (a.main, a.editor)
    });
    if register {
        let errors = register_hotkeys(main, &new.hotkeys);
        app(|a| a.hotkey_errors = errors);
    }
    editor_win::apply_settings(editor);
    schedule_update_checks(main, new.check_updates, false);
    app(|a| a.hotkey_errors.clone())
}

// ---- where pictures go --------------------------------------------------------------------

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    unsafe {
        let mut p: *mut u16 = null_mut();
        if SHGetKnownFolderPath(id, 0, null_mut(), &mut p) == 0 && !p.is_null() {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            CoTaskMemFree(p as _);
            return Some(PathBuf::from(s));
        }
    }
    None
}

fn default_save_dir() -> PathBuf {
    known_folder(&FOLDERID_Pictures)
        .unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join("Pictures"))
        .join("Screenshots")
}

pub fn default_save_dir_text() -> String {
    default_save_dir().to_string_lossy().into_owned()
}

/// Every folder a saved picture is written to.
pub fn save_dirs() -> Vec<PathBuf> {
    let custom: Vec<PathBuf> = app(|a| a.settings.save_folders.iter().map(|f| PathBuf::from(f.trim())).collect());
    if custom.is_empty() {
        vec![default_save_dir()]
    } else {
        custom
    }
}

/// Short description of the save destination for the editor's name panel.
pub fn save_hint() -> String {
    let dirs = save_dirs();
    let custom = app(|a| !a.settings.save_folders.is_empty());
    let first = if custom { dirs[0].to_string_lossy().into_owned() } else { "Pictures\\Screenshots".to_string() };
    match dirs.len() {
        1 => first,
        2 => format!("{first} and 1 more folder"),
        n => format!("{first} and {} more folders", n - 1),
    }
}

/// `Cropmark 2026-11-27 14.03.22`: sorts chronologically and is legal on every filesystem.
pub fn default_base_name() -> String {
    unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        format!("{} {:04}-{:02}-{:02} {:02}.{:02}.{:02}", APP_NAME, t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }
}

/// Decide the file paths for saving `name`.`ext` into each of `dirs`.
///
/// A picture may overwrite files it wrote itself (`own`), but never anyone else's: if the name is
/// taken in any folder, a numbered variant is used in all of them so the copies stay in step.
/// Returns the name actually used and one path per folder.
pub fn plan_save(name: &str, own: &HashSet<PathBuf>, dirs: &[PathBuf], ext: &str) -> (String, Vec<PathBuf>) {
    let paths_for = |n: &str| -> Vec<PathBuf> { dirs.iter().map(|d| d.join(format!("{n}.{ext}"))).collect() };
    let free = |paths: &[PathBuf]| app(|a| paths.iter().all(|p| own.contains(p) || (!a.reserved.contains(p) && !p.exists())));
    let mut candidate = name.to_string();
    let mut n = 2;
    let mut paths = paths_for(&candidate);
    while !free(&paths) {
        candidate = format!("{name} ({n})");
        paths = paths_for(&candidate);
        n += 1;
    }
    app(|a| a.reserved.extend(paths.iter().cloned()));
    (candidate, paths)
}

pub fn submit_save(job: saver::Job) {
    app(|a| a.saver.submit(job));
}

fn file_name_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// "Saved shot.png", or "... to 2 folders" when there are several destinations.
pub fn saved_message(paths: &[PathBuf]) -> String {
    match paths {
        [] => "Nothing to save".into(),
        [one] => format!("Saved {}", file_name_of(one)),
        many => format!("Saved {} to {} folders", file_name_of(&many[0]), many.len()),
    }
}

/// Every kind of picture Cropmark can open, as a file-dialog pattern and as a list.
const OPENABLE: &[&str] = &["png", "jpg", "jpeg", "jpe", "jfif", "bmp", "gif", "tif", "tiff", "webp", "heic", "heif", "ico"];

/// Show the Windows open or save dialog. `save` carries the suggested name and extension.
unsafe fn file_dialog(owner: HWND, save: Option<(&str, &str)>, start_dir: Option<PathBuf>) -> Option<PathBuf> {
    let mut file = [0u16; 1024];
    let patterns = OPENABLE.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";");
    let (filter, ext) = match save {
        Some((name, ext)) => {
            copy_wide(&mut file, &format!("{name}.{ext}"));
            // The type offered first is the one the picture is in now.
            let png = "PNG image (*.png)\0*.png\0";
            let jpeg = "JPEG image (*.jpg)\0*.jpg;*.jpeg\0";
            let both = if ext == "jpg" { format!("{jpeg}{png}\0") } else { format!("{png}{jpeg}\0") };
            (both, ext.to_string())
        }
        None => (format!("Pictures\0{patterns}\0All files (*.*)\0*.*\0\0"), String::new()),
    };
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let dir = wide(&start_dir.unwrap_or_else(|| save_dirs()[0].clone()).to_string_lossy());
    let ext = wide(&ext);
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrInitialDir = dir.as_ptr();
    if save.is_some() {
        // Without a default extension a typed name with none would be saved without one.
        ofn.lpstrDefExt = ext.as_ptr();
    }
    let ok = if save.is_some() {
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

/// Ask which picture to open. Starts in the folder last opened from, or in Downloads, which
/// is where pictures to edit usually come from.
pub unsafe fn open_file_dialog(owner: HWND) -> Option<PathBuf> {
    let start = app(|a| a.last_open_dir.clone()).or_else(|| known_folder(&FOLDERID_Downloads));
    let picked = file_dialog(owner, None, start)?;
    let dir = picked.parent().map(|d| d.to_path_buf());
    app(|a| a.last_open_dir = dir);
    Some(picked)
}

/// Ask where to save, then write in the format the chosen name asks for. This is the one way to
/// replace an existing file, and Windows asks before it does. `Ok(None)` means cancelled.
pub unsafe fn save_as(owner: HWND, img: &Image, name: &str, ext: &str, start_dir: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
    let Some(path) = file_dialog(owner, Some((name, ext)), start_dir) else { return Ok(None) };
    let bytes = encode(img, Format::for_path(&path), PngSpeed::Small)?;
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(Some(path))
}

/// The modern Windows folder picker. `None` if cancelled or unavailable.
pub unsafe fn pick_folder(owner: HWND) -> Option<String> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    let options = dialog.GetOptions().ok()?;
    dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
    dialog.Show(windows::Win32::Foundation::HWND(owner)).ok()?;
    let item = dialog.GetResult().ok()?;
    let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = raw.to_string().ok();
    CoTaskMemFree(raw.0 as _);
    path
}

/// Open a picture file in the editor. Its edits are saved next to it, never over it.
pub unsafe fn open_file(path: &Path) {
    let loaded = std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| cropmark::wic::load(&bytes));
    match loaded {
        Ok(img) => editor_win::open(editor_win::Picture::file(img, path.to_path_buf())),
        Err(e) => notify("Could not open the picture", &format!("{}\n{e}", file_name_of(path))),
    }
}

/// Open whatever picture is on the clipboard: an image copied in a browser or another program,
/// or a picture file copied in Explorer.
pub unsafe fn open_clipboard() {
    let main = app(|a| a.main);
    match clipboard::read(main) {
        Ok(Some(clipboard::Pasted::File(path))) => open_file(&path),
        Ok(Some(clipboard::Pasted::Picture(img))) => editor_win::open(editor_win::Picture::pasted(img, default_base_name())),
        Ok(None) => toast_win::show("There is no picture on the clipboard"),
        Err(e) => toast_win::show(&e),
    }
}

pub unsafe fn shell_open(file: &str, params: &str) {
    let params_w = wide(&format!("\"{params}\""));
    let p = if params.is_empty() { null() } else { params_w.as_ptr() };
    ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(file).as_ptr(), p, null(), SW_SHOWNORMAL);
}

pub unsafe fn open_folder(path: &str) {
    let _ = std::fs::create_dir_all(path);
    shell_open(path, "");
}

// ---- tray ---------------------------------------------------------------------------------

unsafe fn make_icon(size: i32) -> HICON {
    let Some(mut surf) = Surface::new(size, size) else { return null_mut() };
    {
        let px = surf.pixels();
        px.fill(0);
        cropmark::icons::draw_app_icon(&mut Canvas::new(px, size, size), size);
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

/// A Windows notification from the tray icon, for things worth keeping in the notification
/// centre. Passing confirmations use [`toast_win::show`] instead.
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
    let (hk, delay, update) = app(|a| (a.settings.hotkeys.clone(), a.settings.delay_seconds, a.update.clone()));
    let menu = CreatePopupMenu();
    let add = |id: usize, label: &str, key: &str| {
        let text = if key.trim().is_empty() { label.to_string() } else { format!("{label}\t{key}") };
        AppendMenuW(menu, MF_STRING, id, wide(&text).as_ptr());
    };
    let sep = || {
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    };
    if let UpdateStatus::Available(info) = &update {
        add(M_UPDATE, &format!("Install update {}…", describe(&info.version, info.build)), "");
        sep();
    }
    let installed = install::is_installed();
    add(M_AREA, "Capture area", &hk.area);
    add(M_SCREEN, "Capture screen", &hk.fullscreen);
    add(M_WINDOW, "Capture window…", &hk.window);
    add(M_SCROLL, "Scrolling capture", &hk.scroll);
    add(M_REPEAT, "Repeat last area", &hk.repeat_area);
    add(M_DELAYED, &format!("Capture screen in {delay} s"), &hk.delayed_fullscreen);
    add(M_OCR, "Copy text from screen", &hk.ocr);
    sep();
    add(M_OPEN, "Open picture…", "");
    add(M_OPEN_CLIPBOARD, "Open from clipboard", "");
    add(M_FOLDER, "Open screenshots folder", "");
    sep();
    add(M_SETTINGS, "Settings…", "");
    if !installed {
        add(M_INSTALL, "Install Cropmark…", "");
    }
    sep();
    add(M_QUIT, "Quit", "");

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
        M_OCR => capture(Cmd::Ocr),
        M_SCROLL => capture(Cmd::Scroll),
        M_OPEN => {
            if let Some(p) = open_file_dialog(main) {
                open_file(&p);
            }
        }
        M_OPEN_CLIPBOARD => open_clipboard(),
        M_FOLDER => open_folder(&save_dirs()[0].to_string_lossy()),
        M_SETTINGS => settings_win::open(),
        M_UPDATE => install_update(),
        M_INSTALL => do_install(),
        M_QUIT => {
            DestroyWindow(main);
        }
        _ => {}
    }
}

// ---- hotkeys and autostart ----------------------------------------------------------------

fn hotkey_slot(id: HotkeyId) -> i32 {
    HotkeyId::ALL.iter().position(|h| *h == id).unwrap_or(0) as i32 + 1
}

pub unsafe fn unregister_hotkeys() {
    let main = app(|a| a.main);
    for id in HotkeyId::ALL {
        UnregisterHotKey(main, hotkey_slot(id));
    }
}

/// (Re)register every global hotkey. Returns each one that failed, with the reason.
pub unsafe fn register_hotkeys(main: HWND, hk: &Hotkeys) -> Vec<(HotkeyId, String)> {
    let mut failed = Vec::new();
    for id in HotkeyId::ALL {
        UnregisterHotKey(main, hotkey_slot(id));
        let spec = hk.get(id);
        if spec.trim().is_empty() {
            continue;
        }
        match parse_hotkey(spec) {
            Some((mods, vk)) => {
                if RegisterHotKey(main, hotkey_slot(id), mods | MOD_NOREPEAT, vk) == 0 {
                    failed.push((id, "Already used by another program".to_string()));
                }
            }
            None => failed.push((id, "Not a valid shortcut".to_string())),
        }
    }
    failed
}

unsafe fn open_run_key(access: u32) -> Option<HKEY> {
    let mut key: HKEY = null_mut();
    if RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, access, &mut key) == 0 {
        Some(key)
    } else {
        None
    }
}

pub fn autostart_enabled() -> bool {
    unsafe {
        let Some(key) = open_run_key(KEY_QUERY_VALUE) else { return false };
        let found = RegQueryValueExW(key, wide(APP_NAME).as_ptr(), null(), null_mut(), null_mut(), null_mut()) == 0;
        RegCloseKey(key);
        found
    }
}

/// Start `exe` with Windows, or stop starting anything if `None`.
pub fn set_autostart_to(exe: Option<&Path>) {
    unsafe {
        let Some(key) = open_run_key(KEY_SET_VALUE) else { return };
        match exe {
            Some(exe) => {
                let value = wide(&format!("\"{}\"", exe.display()));
                RegSetValueExW(key, wide(APP_NAME).as_ptr(), 0, REG_SZ, value.as_ptr() as *const u8, (value.len() * 2) as u32);
            }
            None => {
                RegDeleteValueW(key, wide(APP_NAME).as_ptr());
            }
        }
        RegCloseKey(key);
    }
}

pub fn set_autostart(on: bool) {
    match (on, std::env::current_exe()) {
        (true, Ok(exe)) => set_autostart_to(Some(&exe)),
        (true, Err(_)) => {}
        (false, _) => set_autostart_to(None),
    }
}

// ---- capture commands ---------------------------------------------------------------------

pub unsafe fn run_cmd(cmd: Cmd) {
    if !app(|a| a.overlay.is_null() && a.scroll.is_null()) {
        // A selection or a scrolling capture is already in progress; a second capture on top
        // of it helps nobody.
        return;
    }
    toast_win::dismiss();
    match cmd {
        Cmd::Area => overlay_win::start(overlay_win::Mode::Area),
        Cmd::PickWindow => overlay_win::start(overlay_win::Mode::Window),
        Cmd::Ocr => overlay_win::start(overlay_win::Mode::Text),
        Cmd::Scroll => overlay_win::start(overlay_win::Mode::Scroll),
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
            None => overlay_win::start(overlay_win::Mode::Area),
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
    let (name, paths) = if after.save_to_folder {
        plan_save(&default_base_name(), &HashSet::new(), &save_dirs(), "png")
    } else {
        (default_base_name(), Vec::new())
    };
    if after.copy_to_clipboard {
        clipboard::set_image(main, img.clone());
    }
    if !paths.is_empty() {
        // With the editor open the save is silent; without it, say where the picture went.
        submit_save(saver::Job { img: img.clone(), paths: paths.clone(), reply_to: 0, announce: !after.open_editor });
    }
    if after.open_editor {
        editor_win::open(editor_win::Picture::capture(img, screen_rect, name, paths));
    } else if after.copy_to_clipboard && paths.is_empty() {
        toast_win::show("Copied to clipboard");
    }
}

// ---- text recognition ---------------------------------------------------------------------

/// Recognise the text in `img` on a worker thread; the result arrives as `WM_OCR_DONE`.
pub unsafe fn start_ocr(img: Image) {
    let (main, keep_breaks) = app(|a| (a.main as isize, a.settings.ocr_keep_line_breaks));
    std::thread::spawn(move || {
        let result = cropmark::ocr::recognize(&img, keep_breaks);
        let ptr = Box::into_raw(Box::new(result));
        unsafe {
            if PostMessageW(main as HWND, WM_OCR_DONE, 0, ptr as isize) == 0 {
                drop(Box::from_raw(ptr));
            }
        }
    });
}

unsafe fn ocr_done(main: HWND, result: Result<String, String>) {
    match result {
        Ok(text) if text.trim().is_empty() => toast_win::show("No text found there"),
        Ok(text) => {
            if clipboard::set_text(main, &text) {
                toast_win::show(&format!("Copied text: {text}"));
            } else {
                toast_win::show("The clipboard is busy, try again");
            }
        }
        Err(e) => notify("Text recognition", &e),
    }
}

// ---- updates ------------------------------------------------------------------------------

/// A temporary file name no other download in this run is using. Checking and installing can
/// overlap, and a shared name would let one download overwrite the other.
fn temp_download_path(ext: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("cropmark-update-{}-{n}.{ext}", std::process::id()))
}

/// Download `url` to `dest`. Only secure web addresses are accepted, plus this machine itself,
/// which is how the update path is tested.
fn download(url: &str, dest: &Path) -> Result<(), String> {
    let local = url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost");
    if !url.starts_with("https://") && !local {
        return Err("the update address must start with https://".into());
    }
    // A changing query string keeps Windows from answering out of its download cache.
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let full = format!("{url}{}t={stamp}", if url.contains('?') { '&' } else { '?' });
    let hr = unsafe {
        CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
        let hr = URLDownloadToFileW(null_mut(), wide(&full).as_ptr(), wide(&dest.to_string_lossy()).as_ptr(), 0, null_mut());
        CoUninitialize();
        hr
    };
    if hr != 0 {
        let _ = std::fs::remove_file(dest);
        // The code helps if someone reports the problem; the words are for everyone else.
        return Err(format!("the server could not be reached, error {:08X}", hr as u32));
    }
    Ok(())
}

fn fetch_manifest(url: &str) -> Result<UpdateInfo, String> {
    let tmp = temp_download_path("json");
    download(url, &tmp)?;
    let too_big = std::fs::metadata(&tmp).map(|m| m.len() > 64 * 1024).unwrap_or(true);
    let text = if too_big { Err(()) } else { std::fs::read_to_string(&tmp).map_err(|_| ()) };
    let _ = std::fs::remove_file(&tmp);
    parse_manifest(&text.map_err(|_| "no update information was found at the update address".to_string())?)
}

/// The updater's view of the network.
struct Net {
    manifest_url: String,
}

impl cropmark::update::Source for Net {
    fn manifest(&self) -> Result<UpdateInfo, String> {
        fetch_manifest(&self.manifest_url)
    }

    fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        let tmp = temp_download_path("download");
        download(url, &tmp)?;
        let bytes = std::fs::read(&tmp).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&tmp);
        bytes
    }

    fn pause(&self, attempt: u32) {
        std::thread::sleep(std::time::Duration::from_secs(2 * attempt as u64));
    }
}

/// What an install attempt came to, as posted back from its worker thread.
enum Installed {
    /// A verified program file, written to a temporary path, and the release it belongs to.
    Ready(UpdateInfo, PathBuf),
    UpToDate,
    Failed(FetchError),
}

fn update_url() -> String {
    app(|a| {
        let url = a.settings.update_url.trim();
        if url.is_empty() { DEFAULT_UPDATE_URL.to_string() } else { url.to_string() }
    })
}

/// Look for a newer build on a worker thread; the result arrives as `WM_UPDATE_DONE`.
pub unsafe fn check_updates() {
    let url = update_url();
    let started = app(|a| {
        // A check would overwrite the status an install in progress is reporting.
        if matches!(a.update, UpdateStatus::Checking | UpdateStatus::Installing(_)) {
            return None;
        }
        a.update = UpdateStatus::Checking;
        Some(a.main as isize)
    });
    let Some(main) = started else { return };
    settings_win::refresh_update();
    std::thread::spawn(move || {
        let ptr = Box::into_raw(Box::new(fetch_manifest(&url)));
        unsafe {
            if PostMessageW(main as HWND, WM_UPDATE_DONE, 0, ptr as isize) == 0 {
                drop(Box::from_raw(ptr));
            }
        }
    });
}

unsafe fn update_done(result: Result<UpdateInfo, String>) {
    if matches!(app(|a| a.update.clone()), UpdateStatus::Installing(_)) {
        // An install started while this check was running; its outcome is what counts.
        return;
    }
    let status = match result {
        Ok(info) if is_newer(cropmark::VERSION, cropmark::build_number(), &info) => UpdateStatus::Available(info),
        Ok(_) => UpdateStatus::UpToDate,
        Err(e) => UpdateStatus::Failed(e),
    };
    let announce = app(|a| {
        a.update = status.clone();
        match &status {
            UpdateStatus::Available(info) => {
                let key = (info.version.clone(), info.build);
                let fresh = a.update_announced.as_ref() != Some(&key);
                a.update_announced = Some(key);
                fresh.then(|| describe(&info.version, info.build))
            }
            _ => None,
        }
    });
    if let Some(version) = announce {
        notify("A Cropmark update is available", &format!("Version {version} is ready. Open the tray menu to install it."));
    }
    settings_win::refresh_update();
}

/// Download the newest build on a worker thread, verify it, and (in `update_ready`) swap it in
/// and restart. Only ever runs because the user asked for it.
///
/// What an earlier check announced is used only for the progress text: the worker looks up the
/// release information again, because a newer build may have been published since.
pub unsafe fn install_update() {
    let announced = match app(|a| a.update.clone()) {
        UpdateStatus::Available(info) => info,
        _ => return,
    };
    let url = update_url();
    let (main, attempt) = app(|a| {
        a.update = UpdateStatus::Installing(describe(&announced.version, announced.build));
        a.pending_update = Some(announced);
        a.install_attempt += 1;
        (a.main as isize, a.install_attempt)
    });
    settings_win::refresh_update();
    // However the network behaves, the app must not sit on "Installing…" for ever.
    SetTimer(main as HWND, TIMER_INSTALL_LIMIT, INSTALL_TIME_LIMIT_MS, None);
    std::thread::spawn(move || {
        let net = Net { manifest_url: url };
        let outcome = match cropmark::update::fetch_update(&net, cropmark::VERSION, cropmark::build_number(), DEFAULT_EXE_URL) {
            Ok(Fetched::Ready(info, bytes)) => {
                let path = temp_download_path("exe");
                match std::fs::write(&path, &bytes) {
                    Ok(()) => Installed::Ready(info, path),
                    Err(e) => Installed::Failed(FetchError::Unreachable(format!("it could not be stored: {e}"))),
                }
            }
            Ok(Fetched::UpToDate) => Installed::UpToDate,
            Err(e) => Installed::Failed(e),
        };
        let ptr = Box::into_raw(Box::new((attempt, outcome)));
        unsafe {
            if PostMessageW(main as HWND, WM_UPDATE_READY, 0, ptr as isize) == 0 {
                drop(Box::from_raw(ptr));
            }
        }
    });
}

/// Put the update back on offer after an install that did not happen.
unsafe fn install_abandoned(title: &str, message: &str) {
    app(|a| a.update = a.pending_update.take().map_or(UpdateStatus::Unknown, UpdateStatus::Available));
    settings_win::refresh_update();
    notify(title, message);
}

unsafe fn update_ready(main: HWND, attempt: u64, outcome: Installed) {
    let current = app(|a| a.install_attempt == attempt && matches!(a.update, UpdateStatus::Installing(_)));
    if !current {
        // An attempt that already timed out has finished after all: throw its file away.
        if let Installed::Ready(_, path) = outcome {
            let _ = std::fs::remove_file(path);
        }
        return;
    }
    KillTimer(main, TIMER_INSTALL_LIMIT);
    match outcome {
        Installed::Ready(_info, tmp) => match install::swap_in(&tmp) {
            Ok(exe) => {
                app(|a| a.pending_update = None);
                if app(|a| a.editor.is_null()) {
                    app(|a| a.relaunch = Some((exe, vec!["--updated".into()])));
                    DestroyWindow(main);
                } else {
                    // Restarting now would throw away whatever is open in the editor.
                    app(|a| a.update = UpdateStatus::UpToDate);
                    settings_win::refresh_update();
                    notify("The update is installed", "It takes effect the next time Cropmark starts.");
                }
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                install_abandoned("The update was not installed", &format!("{e}. The current version is unchanged."));
            }
        },
        Installed::UpToDate => {
            app(|a| {
                a.update = UpdateStatus::UpToDate;
                a.pending_update = None;
            });
            settings_win::refresh_update();
            toast_win::show("Cropmark is already up to date");
        }
        Installed::Failed(FetchError::NoChecksum) => {
            install_abandoned("The update was not installed", &FetchError::NoChecksum.message());
            open_update_page();
        }
        Installed::Failed(e) => install_abandoned("The update was not installed", &e.message()),
    }
}

/// The install has taken longer than any download of a few megabytes should.
unsafe fn install_timed_out(main: HWND) {
    KillTimer(main, TIMER_INSTALL_LIMIT);
    if !matches!(app(|a| a.update.clone()), UpdateStatus::Installing(_)) {
        return;
    }
    // Moving the counter on means a late result from that attempt is ignored when it arrives.
    app(|a| a.install_attempt += 1);
    install_abandoned(
        "The update was not installed",
        "The download took too long, so it was stopped. The current version is unchanged; try again later.",
    );
}

// ---- installing ---------------------------------------------------------------------------

pub fn install_state() -> cropmark::settings_ui::InstallState {
    cropmark::settings_ui::InstallState { installed: install::is_installed(), location: install::running_from() }
}

/// Install this copy and carry on as the installed one.
pub unsafe fn do_install() {
    if install::is_installed() {
        // Already in place: just make sure the shortcut and registrations are intact.
        let _ = install::install();
        toast_win::show("Cropmark is already installed");
        return;
    }
    if !app(|a| a.editor.is_null()) {
        toast_win::show("Close the editor first, then install");
        return;
    }
    match install::install() {
        Ok((exe, note)) => {
            if let Some(note) = note {
                notify("Cropmark is installed, with one exception", &note);
            }
            let main = app(|a| {
                a.relaunch = Some((exe, vec!["--installed".into()]));
                a.main
            });
            DestroyWindow(main);
        }
        Err(e) => notify("Cropmark could not be installed", &e),
    }
}

/// Remove the installed copy after asking, then quit.
pub unsafe fn do_uninstall(owner: HWND) {
    let text = "Remove Cropmark from this computer?\n\nYour settings and your screenshots are kept.";
    if MessageBoxW(owner, wide(text).as_ptr(), wide(APP_NAME).as_ptr(), MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    match install::uninstall() {
        Ok(()) => {
            DestroyWindow(app(|a| a.main));
        }
        Err(e) => notify("Cropmark could not be removed completely", &e),
    }
}

pub unsafe fn open_update_page() {
    let page = app(|a| match &a.update {
        UpdateStatus::Available(info) if !info.page.is_empty() => info.page.clone(),
        _ => RELEASES_PAGE.to_string(),
    });
    shell_open(&page, "");
}

/// Arm or disarm the automatic checks. `at_startup` also schedules one shortly after launch.
unsafe fn schedule_update_checks(main: HWND, enabled: bool, at_startup: bool) {
    KillTimer(main, TIMER_UPDATE_DAILY);
    if enabled {
        SetTimer(main, TIMER_UPDATE_DAILY, DAY_MS, None);
        if at_startup {
            SetTimer(main, TIMER_UPDATE_SOON, FIRST_UPDATE_CHECK_MS, None);
        }
    } else {
        KillTimer(main, TIMER_UPDATE_SOON);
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
        "ocr" | "text" => Queued::Cmd(Cmd::Ocr),
        "scroll" | "scrolling" => Queued::Cmd(Cmd::Scroll),
        "settings" => Queued::Settings,
        "install" => Queued::Install,
        "uninstall" => Queued::Uninstall,
        // Passed by the app to itself when it restarts after installing or updating.
        "installed" => Queued::Note("Cropmark is installed and will start with Windows".into()),
        "updated" => Queued::Note(format!("Cropmark was updated to version {}", version_text())),
        "open" => Queued::Open(args.get(1)?.clone()),
        "quit" | "exit" => Queued::Quit,
        // A bare path (e.g. from "Open with") opens that image.
        _ if Path::new(&args[0]).is_file() => Queued::Open(args[0].clone()),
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
            Queued::Open(path) => open_file(Path::new(&path)),
            Queued::Settings => settings_win::open(),
            Queued::Install => do_install(),
            Queued::Uninstall => do_uninstall(null_mut()),
            Queued::Note(text) => {
                install::refresh_registration();
                toast_win::show(&text);
            }
            Queued::Quit => {
                DestroyWindow(main);
                break;
            }
        }
    }
}

// ---- main window --------------------------------------------------------------------------

unsafe fn save_done(done: saver::Done) {
    let editor = app(|a| {
        // The files exist now (or never will), so their names no longer need holding.
        for p in &done.paths {
            a.reserved.remove(p);
        }
        a.editor
    });
    let to_editor = done.reply_to != 0 && done.reply_to == editor as isize;
    if !done.errors.is_empty() {
        let msg = format!("Save failed: {}", done.errors.join("; "));
        if to_editor {
            editor_win::save_failed(editor, &msg);
        } else {
            notify("Could not save the screenshot", &done.errors.join("\n"));
        }
    } else if done.announce {
        let msg = saved_message(&done.paths);
        if to_editor {
            editor_win::toast(editor, msg);
        } else {
            toast_win::show(&msg);
        }
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            if let Some(id) = HotkeyId::ALL.get((wp as usize).wrapping_sub(1)) {
                run_cmd(match id {
                    HotkeyId::Area => Cmd::Area,
                    HotkeyId::Fullscreen => Cmd::Screen,
                    HotkeyId::Window => Cmd::ActiveWindow,
                    HotkeyId::Repeat => Cmd::Repeat,
                    HotkeyId::Delayed => Cmd::Delayed,
                    HotkeyId::Ocr => Cmd::Ocr,
                    HotkeyId::Scroll => Cmd::Scroll,
                });
            }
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
        WM_SAVE_DONE => {
            save_done(*Box::from_raw(lp as *mut saver::Done));
            0
        }
        WM_OCR_DONE => {
            ocr_done(hwnd, *Box::from_raw(lp as *mut Result<String, String>));
            0
        }
        WM_UPDATE_DONE => {
            update_done(*Box::from_raw(lp as *mut Result<UpdateInfo, String>));
            0
        }
        WM_UPDATE_READY => {
            let (attempt, outcome) = *Box::from_raw(lp as *mut (u64, Installed));
            update_ready(hwnd, attempt, outcome);
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_DELAY => {
                    KillTimer(hwnd, TIMER_DELAY);
                    run_cmd(Cmd::Screen);
                }
                TIMER_UPDATE_SOON => {
                    KillTimer(hwnd, TIMER_UPDATE_SOON);
                    check_updates();
                }
                TIMER_UPDATE_DAILY => check_updates(),
                TIMER_CLEANUP => {
                    KillTimer(hwnd, TIMER_CLEANUP);
                    install::remove_previous_version();
                }
                TIMER_INSTALL_LIMIT => install_timed_out(hwnd),
                TIMER_HINT => {
                    KillTimer(hwnd, TIMER_HINT);
                    let settings = app(|a| {
                        a.settings.install_hint_shown = true;
                        a.settings.clone()
                    });
                    store_settings(&settings);
                    notify(
                        "Cropmark is running",
                        "It lives in the tray, next to the clock. To start it with Windows and add it to the Start menu, choose Install from its menu.",
                    );
                }
                _ => {}
            }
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
            // Let every queued save reach the disk before the process goes away.
            app(|a| a.saver.finish());
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn install_crash_log() {
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::create_dir_all(config_dir());
        let _ = std::fs::write(config_dir().join("crash.log"), format!("{} {}\n{info}\n", APP_NAME, version_text()));
    }));
}

pub fn run() {
    unsafe {
        install_crash_log();
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let args: Vec<String> = std::env::args().skip(1).collect();

        let mut mutex = CreateMutexW(null(), 0, wide(MUTEX_NAME).as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Normally a second launch just passes its request to the copy already running.
            // But if that copy is an older version, this is someone starting a newer download:
            // the old one should make way, or they would be stuck on it.
            let mut took_over = false;
            if running_copy_is_older() {
                CloseHandle(mutex);
                ask_to_quit(MAIN_CLASS);
                mutex = CreateMutexW(null(), 0, wide(MUTEX_NAME).as_ptr());
                took_over = GetLastError() != ERROR_ALREADY_EXISTS;
            }
            if !took_over {
                forward_to_running_instance(&args);
                return;
            }
        }

        // The file and folder dialogs are COM objects that expect a single-threaded apartment.
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        ask_to_quit(OLD_MAIN_CLASS);
        adopt_previous_autostart();

        let hinst = GetModuleHandleW(null());
        let Some(fonts) = Fonts::load_system() else {
            MessageBoxW(
                null_mut(),
                wide("No usable system font was found, so Cropmark cannot draw its interface.").as_ptr(),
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
        settings_win::register(hinst, icon_big, icon_small);
        overlay_win::register(hinst);
        pin::register(hinst);
        toast_win::register(hinst);
        scroll_win::register(hinst);

        let main = CreateWindowExW(0, class.as_ptr(), wide(&instance_title()).as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null());
        if main.is_null() {
            return;
        }
        let hotkeys = settings.hotkeys.clone();
        let check_updates_enabled = settings.check_updates;
        let show_install_hint = !settings.install_hint_shown && !install::is_installed() && args.is_empty();
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hinst,
                main,
                settings,
                fonts: Rc::new(fonts),
                editor: null_mut(),
                overlay: null_mut(),
                settings_win: null_mut(),
                toast: null_mut(),
                scroll: null_mut(),
                last_area: None,
                last_open_dir: None,
                update: UpdateStatus::Unknown,
                hotkey_errors: Vec::new(),
                update_announced: None,
                pending_update: None,
                install_attempt: 0,
                relaunch: None,
                reserved: HashSet::new(),
                saver: saver::Saver::start(main, WM_SAVE_DONE),
                queue: Vec::new(),
            })
        });

        tray_add(main, icon_small);
        let failed = register_hotkeys(main, &hotkeys);
        if !failed.is_empty() {
            let lines: Vec<String> = failed.iter().map(|(id, why)| format!("{} ({}): {why}", id.label(), hotkeys.get(*id))).collect();
            notify("Some shortcuts are unavailable", &format!("{}\nChange them in Settings.", lines.join("\n")));
        }
        app(|a| a.hotkey_errors = failed);
        schedule_update_checks(main, check_updates_enabled, true);
        // Registrations written by an older version are brought up to date.
        install::refresh_registration();
        // The file an update replaced may still be in use by the copy that is just exiting.
        if !install::remove_previous_version() {
            SetTimer(main, TIMER_CLEANUP, 5000, None);
        }
        if show_install_hint {
            SetTimer(main, TIMER_HINT, 2500, None);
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

        // Hand over to the installed copy or the new version, if that is why we are exiting.
        // The single-instance lock goes first, or the newcomer would think we are still here.
        let relaunch = APP.with(|a| a.borrow_mut().as_mut().and_then(|a| a.relaunch.take()));
        if !mutex.is_null() {
            CloseHandle(mutex);
        }
        if let Some((exe, args)) = relaunch {
            let _ = std::process::Command::new(exe).args(args).spawn();
        }
    }
}
