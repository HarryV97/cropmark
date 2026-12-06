//! Installing, uninstalling and replacing the program file.
//!
//! "Installed" here means what it means for most per-user Windows programs: the executable
//! lives in `%LOCALAPPDATA%\Programs\Cropmark`, there is a Start menu shortcut, the app starts
//! with Windows, and it is listed under Settings > Apps with a working Uninstall button. None of
//! it needs administrator rights, and nothing is written outside the user's own profile.

use super::util::wide;
use super::{set_autostart_to, APP_NAME};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteKeyW, RegDeleteTreeW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Cropmark";
const CLASSES: &str = "Software\\Classes";
/// The file type Cropmark offers itself under in Explorer's "Open with" menu.
const PROGID: &str = "Cropmark.Picture";
/// Right-click entry for every file Windows considers a picture.
const EDIT_VERB: &str = "Software\\Classes\\SystemFileAssociations\\image\\shell\\Cropmark";
/// Extensions to appear under "Open with". Cropmark never makes itself the default program.
const OPEN_WITH: [&str; 12] = [".png", ".jpg", ".jpeg", ".jpe", ".jfif", ".bmp", ".gif", ".tif", ".tiff", ".webp", ".heic", ".ico"];
const EXE_NAME: &str = "cropmark.exe";
/// The previous program file during an update. It cannot be deleted while it is still running,
/// so it is renamed out of the way and removed the next time the app starts.
const OLD_EXE_NAME: &str = "cropmark.old.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn profile_dir(var: &str, fallback: &[&str]) -> PathBuf {
    std::env::var(var).map(PathBuf::from).unwrap_or_else(|_| {
        let mut p = PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into()));
        p.extend(fallback);
        p
    })
}

pub fn install_dir() -> PathBuf {
    profile_dir("LOCALAPPDATA", &["AppData", "Local"]).join("Programs").join(APP_NAME)
}

pub fn installed_exe() -> PathBuf {
    install_dir().join(EXE_NAME)
}

fn start_menu_link() -> PathBuf {
    profile_dir("APPDATA", &["AppData", "Roaming"])
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join(format!("{APP_NAME}.lnk"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_lowercase();
    norm(a) == norm(b)
}

/// True when the running program is the installed copy.
pub fn is_installed() -> bool {
    std::env::current_exe().map(|exe| same_file(&exe, &installed_exe())).unwrap_or(false)
}

/// Folder the running program lives in, for display.
pub fn running_from() -> String {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_string_lossy().into_owned())).unwrap_or_default()
}

/// Windows tags downloaded files and then warns before running them. For a program that starts
/// at every login that warning would never go away, so the tag is removed from our own file.
pub fn strip_download_mark(path: &Path) {
    let _ = std::fs::remove_file(format!("{}:Zone.Identifier", path.display()));
}

unsafe fn create_shortcut(target: &Path, link: &Path) -> Result<(), String> {
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let fail = |e: windows::core::Error| format!("could not create the Start menu shortcut ({})", e.message());
    if let Some(dir) = link.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let shell_link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(fail)?;
    let target_w = wide(&target.to_string_lossy());
    shell_link.SetPath(PCWSTR(target_w.as_ptr())).map_err(fail)?;
    let description = wide("Screenshot and annotation tool");
    shell_link.SetDescription(PCWSTR(description.as_ptr())).map_err(fail)?;
    if let Some(dir) = target.parent() {
        let dir_w = wide(&dir.to_string_lossy());
        shell_link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr())).map_err(fail)?;
    }
    let file: IPersistFile = shell_link.cast().map_err(fail)?;
    let link_w = wide(&link.to_string_lossy());
    file.Save(PCWSTR(link_w.as_ptr()), true).map_err(fail)?;
    Ok(())
}

unsafe fn reg_set_str(key: HKEY, name: &str, value: &str) {
    let v = wide(value);
    RegSetValueExW(key, wide(name).as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
}

unsafe fn reg_set_dword(key: HKEY, name: &str, value: u32) {
    RegSetValueExW(key, wide(name).as_ptr(), 0, REG_DWORD, &value as *const u32 as *const u8, 4);
}

/// Create `path` under HKEY_CURRENT_USER and set its default value (`name` "") or a named value.
unsafe fn reg_write(path: &str, name: &str, value: &str) {
    let mut key: HKEY = null_mut();
    if RegCreateKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, null(), 0, KEY_SET_VALUE, null(), &mut key, null_mut()) == 0 {
        reg_set_str(key, name, value);
        RegCloseKey(key);
    }
}

/// Offer Cropmark for pictures in Explorer: an "Edit with Cropmark" item when right-clicking a
/// picture, and an entry in its "Open with" list. The default program is left alone.
unsafe fn register_file_types(exe: &Path) {
    let exe_text = exe.to_string_lossy();
    let command = format!("\"{exe_text}\" open \"%1\"");
    let icon = format!("\"{exe_text}\",0");

    reg_write(EDIT_VERB, "", "Edit with Cropmark");
    reg_write(EDIT_VERB, "MUIVerb", "Edit with Cropmark");
    reg_write(EDIT_VERB, "Icon", &icon);
    reg_write(&format!("{EDIT_VERB}\\command"), "", &command);

    let progid = format!("{CLASSES}\\{PROGID}");
    reg_write(&progid, "", "Picture");
    reg_write(&progid, "FriendlyTypeName", "Picture");
    reg_write(&format!("{progid}\\DefaultIcon"), "", &icon);
    reg_write(&format!("{progid}\\shell\\open"), "FriendlyAppName", APP_NAME);
    reg_write(&format!("{progid}\\shell\\open\\command"), "", &command);
    for ext in OPEN_WITH {
        reg_write(&format!("{CLASSES}\\{ext}\\OpenWithProgids"), PROGID, "");
    }

    // Under "Choose another app", Windows names programs by this key.
    let app_key = format!("{CLASSES}\\Applications\\{EXE_NAME}");
    reg_write(&app_key, "FriendlyAppName", APP_NAME);
    reg_write(&format!("{app_key}\\shell\\open\\command"), "", &command);
    for ext in OPEN_WITH {
        reg_write(&format!("{app_key}\\SupportedTypes"), ext, "");
    }
    SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null());
}

unsafe fn unregister_file_types() {
    RegDeleteTreeW(HKEY_CURRENT_USER, wide(EDIT_VERB).as_ptr());
    RegDeleteTreeW(HKEY_CURRENT_USER, wide(&format!("{CLASSES}\\{PROGID}")).as_ptr());
    RegDeleteTreeW(HKEY_CURRENT_USER, wide(&format!("{CLASSES}\\Applications\\{EXE_NAME}")).as_ptr());
    for ext in OPEN_WITH {
        // Only our own entry goes; whatever else the extension lists is not ours to touch.
        RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(&format!("{CLASSES}\\{ext}\\OpenWithProgids")).as_ptr(), wide(PROGID).as_ptr());
    }
    SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null());
}

/// The entry that makes the app appear under Settings > Apps, with its Uninstall button.
unsafe fn write_uninstall_entry(exe: &Path) {
    let mut key: HKEY = null_mut();
    if RegCreateKeyExW(HKEY_CURRENT_USER, wide(UNINSTALL_KEY).as_ptr(), 0, null(), 0, KEY_SET_VALUE, null(), &mut key, null_mut()) != 0 {
        return;
    }
    let exe_text = exe.to_string_lossy();
    reg_set_str(key, "DisplayName", APP_NAME);
    reg_set_str(key, "DisplayVersion", cropmark::VERSION);
    reg_set_str(key, "Publisher", APP_NAME);
    reg_set_str(key, "DisplayIcon", &exe_text);
    reg_set_str(key, "InstallLocation", &exe.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
    reg_set_str(key, "UninstallString", &format!("\"{exe_text}\" uninstall"));
    reg_set_dword(key, "NoModify", 1);
    reg_set_dword(key, "NoRepair", 1);
    if let Ok(meta) = std::fs::metadata(exe) {
        reg_set_dword(key, "EstimatedSize", (meta.len() / 1024) as u32);
    }
    RegCloseKey(key);
}

/// Copy the running program into place and register it. Returns the installed file and, if the
/// shortcut could not be made, a note about that (the install itself still stands).
pub unsafe fn install() -> Result<(PathBuf, Option<String>), String> {
    let src = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    let dst = installed_exe();
    if !same_file(&src, &dst) {
        std::fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        std::fs::copy(&src, &dst).map_err(|e| format!("could not copy the program to {}: {e}", dir.display()))?;
    }
    strip_download_mark(&dst);
    let note = create_shortcut(&dst, &start_menu_link()).err();
    set_autostart_to(Some(&dst));
    write_uninstall_entry(&dst);
    register_file_types(&dst);
    Ok((dst, note))
}

/// Keep the registrations current after the app updates itself, which also gives copies
/// installed before a registration existed the newer ones.
pub unsafe fn refresh_registration() {
    if is_installed() {
        write_uninstall_entry(&installed_exe());
        register_file_types(&installed_exe());
    }
}

/// Undo everything [`install`] registered and arrange for the program file to be deleted once
/// this process has exited. Settings and screenshots are left alone.
pub unsafe fn uninstall() -> Result<(), String> {
    set_autostart_to(None);
    let _ = std::fs::remove_file(start_menu_link());
    unregister_file_types();
    RegDeleteKeyW(HKEY_CURRENT_USER, wide(UNINSTALL_KEY).as_ptr());
    schedule_removal()
}

/// A running program cannot delete its own file. Hand that to a short script that waits for
/// this process to end, then removes exactly the files we put there, the folder if that leaves
/// it empty, and finally itself.
fn schedule_removal() -> Result<(), String> {
    let dir = install_dir();
    if !dir.exists() {
        return Ok(());
    }
    // A percent sign in a path would otherwise be read as the start of a variable.
    let quote = |p: &Path| p.to_string_lossy().replace('%', "%%");
    let (exe, old) = (quote(&installed_exe()), quote(&dir.join(OLD_EXE_NAME)));
    let script = format!(
        "@echo off\r\nchcp 65001 >nul\r\nset n=0\r\n:again\r\ndel \"{exe}\" >nul 2>&1\r\nif not exist \"{exe}\" goto done\r\nset /a n+=1\r\nif %n% GEQ 40 goto done\r\nping -n 2 127.0.0.1 >nul\r\ngoto again\r\n:done\r\ndel \"{old}\" >nul 2>&1\r\nrmdir \"{dir}\" >nul 2>&1\r\ndel \"%~f0\" >nul 2>&1\r\n",
        dir = quote(&dir)
    );
    let bat = std::env::temp_dir().join("cropmark-uninstall.bat");
    std::fs::write(&bat, script).map_err(|e| e.to_string())?;
    std::process::Command::new("cmd.exe").arg("/C").arg(&bat).creation_flags(CREATE_NO_WINDOW).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Put a downloaded, already verified program file in place of the running one.
/// Windows will not overwrite a running program but does allow renaming it, so the current
/// file steps aside and the new one takes its name.
pub fn swap_in(new_file: &Path) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let old = exe.with_file_name(OLD_EXE_NAME);
    let _ = std::fs::remove_file(&old);
    // An antivirus scan of a freshly downloaded program can hold it for a moment; keep trying
    // for a few seconds before calling it a failure.
    let retry = |what: &mut dyn FnMut() -> std::io::Result<()>| -> std::io::Result<()> {
        let mut result = what();
        for _ in 0..20 {
            if result.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            result = what();
        }
        result
    };
    retry(&mut || std::fs::rename(&exe, &old)).map_err(|e| format!("The program file could not be replaced ({e})"))?;
    if let Err(e) = retry(&mut || std::fs::copy(new_file, &exe).map(|_| ())) {
        // Put the working copy back rather than leave nothing under the real name.
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("The new version could not be put in place ({e})"));
    }
    let _ = std::fs::remove_file(new_file);
    strip_download_mark(&exe);
    Ok(exe)
}

/// Remove the file a previous update left behind. Fails harmlessly while that copy is still
/// shutting down, which is why it is tried again a little later.
pub fn remove_previous_version() -> bool {
    match std::env::current_exe() {
        Ok(exe) => {
            let old = exe.with_file_name(OLD_EXE_NAME);
            !old.exists() || std::fs::remove_file(&old).is_ok()
        }
        Err(_) => true,
    }
}
