//! User settings, stored as JSON. Every field has a default so a partial or older file still loads.

use serde::{Deserialize, Serialize};

/// Bumped when a default changes in a way that existing files should pick up.
pub const SETTINGS_VERSION: u32 = 2;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hotkeys {
    pub area: String,
    pub fullscreen: String,
    pub window: String,
    pub repeat_area: String,
    pub delayed_fullscreen: String,
    pub ocr: String,
    pub scroll: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            fullscreen: "Ctrl+Shift+1".into(),
            area: "Ctrl+Shift+2".into(),
            window: "Ctrl+Shift+3".into(),
            repeat_area: "Ctrl+Shift+4".into(),
            delayed_fullscreen: "Ctrl+Shift+5".into(),
            ocr: "Ctrl+Shift+6".into(),
            scroll: "Ctrl+Shift+7".into(),
        }
    }
}

/// One entry per global shortcut, in the order the settings window lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HotkeyId {
    Area,
    Fullscreen,
    Window,
    Repeat,
    Delayed,
    Ocr,
    Scroll,
}

impl HotkeyId {
    pub const ALL: [HotkeyId; 7] = [
        HotkeyId::Area,
        HotkeyId::Fullscreen,
        HotkeyId::Window,
        HotkeyId::Scroll,
        HotkeyId::Repeat,
        HotkeyId::Delayed,
        HotkeyId::Ocr,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HotkeyId::Area => "Capture area",
            HotkeyId::Fullscreen => "Capture screen",
            HotkeyId::Window => "Capture active window",
            HotkeyId::Repeat => "Repeat last area",
            HotkeyId::Delayed => "Capture screen after a delay",
            HotkeyId::Ocr => "Copy text from screen (OCR)",
            HotkeyId::Scroll => "Scrolling capture",
        }
    }
}

impl Hotkeys {
    pub fn get(&self, id: HotkeyId) -> &String {
        match id {
            HotkeyId::Area => &self.area,
            HotkeyId::Fullscreen => &self.fullscreen,
            HotkeyId::Window => &self.window,
            HotkeyId::Repeat => &self.repeat_area,
            HotkeyId::Delayed => &self.delayed_fullscreen,
            HotkeyId::Ocr => &self.ocr,
            HotkeyId::Scroll => &self.scroll,
        }
    }

    pub fn set(&mut self, id: HotkeyId, value: String) {
        *match id {
            HotkeyId::Area => &mut self.area,
            HotkeyId::Fullscreen => &mut self.fullscreen,
            HotkeyId::Window => &mut self.window,
            HotkeyId::Repeat => &mut self.repeat_area,
            HotkeyId::Delayed => &mut self.delayed_fullscreen,
            HotkeyId::Ocr => &mut self.ocr,
            HotkeyId::Scroll => &mut self.scroll,
        } = value;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AfterCapture {
    pub open_editor: bool,
    pub copy_to_clipboard: bool,
    pub save_to_folder: bool,
}

impl Default for AfterCapture {
    fn default() -> Self {
        Self { open_editor: true, copy_to_clipboard: false, save_to_folder: true }
    }
}

/// What to do when the editor is closed with edits that have not been saved.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OnClose {
    /// Offer to save the edited picture under a name.
    #[default]
    Ask,
    /// Save over the automatically saved file without asking.
    Save,
    /// Close; the edits survive only on the clipboard.
    Discard,
}

/// What the editor does once a picture has been copied with Ctrl+C or the Copy button.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AfterCopy {
    /// Keep the editor open, as it was.
    Stay,
    /// Send the editor to the taskbar, picture and edits intact.
    #[serde(alias = "minimize")]
    Minimise,
    /// Close the editor: copying is the last step. Unsaved edits are handled the same way as
    /// for any other close.
    #[default]
    Close,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub hotkeys: Hotkeys,
    pub after_capture: AfterCapture,
    /// Folders every saved screenshot is written to. Empty means `Pictures\Screenshots`.
    pub save_folders: Vec<String>,
    /// Pre-version-2 single folder; read for migration, never written.
    #[serde(skip_serializing)]
    save_folder: String,
    pub on_close_edited: OnClose,
    pub after_copy: AfterCopy,
    /// Esc in the editor copies the image before closing, so a capture is never lost by accident.
    pub esc_copies: bool,
    /// Show the magnifier while selecting an area.
    pub area_lens: bool,
    /// Plain mouse wheel zooms the editor. When off it scrolls and Ctrl+wheel zooms.
    pub wheel_zooms: bool,
    /// Seconds to wait for a delayed capture.
    pub delay_seconds: u32,
    /// Keep the line breaks of recognised text. When off, lines are joined with spaces.
    pub ocr_keep_line_breaks: bool,
    /// Tallest picture a scrolling capture may produce, in pixels.
    pub scroll_max_height: u32,
    /// Look for a newer build at startup and once a day.
    pub check_updates: bool,
    /// Where to look for `version.json`. Empty means the project's own release page.
    pub update_url: String,
    /// The one-time "you can install me" notice has been shown.
    pub install_hint_shown: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            hotkeys: Hotkeys::default(),
            after_capture: AfterCapture::default(),
            save_folders: Vec::new(),
            save_folder: String::new(),
            on_close_edited: OnClose::default(),
            after_copy: AfterCopy::default(),
            esc_copies: true,
            area_lens: true,
            wheel_zooms: true,
            delay_seconds: 3,
            ocr_keep_line_breaks: true,
            scroll_max_height: 20_000,
            check_updates: true,
            update_url: String::new(),
            install_hint_shown: false,
        }
    }
}

impl Settings {
    /// Parse a settings file. The flag is true when the file came from an older version and was
    /// upgraded, in which case the caller should write it back.
    pub fn load(s: &str) -> (Settings, bool) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(s) else { return (Settings::default(), false) };
        let file_version = value.get("version").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
        let mut settings: Settings = serde_json::from_value(value).unwrap_or_default();
        let upgraded = file_version < SETTINGS_VERSION;
        if file_version < 2 {
            // Version 1 wrote its defaults to disk on first run, which froze "save automatically"
            // at off. Version 2 turns it on by default, so carry that default over.
            settings.after_capture.save_to_folder = true;
            if !settings.save_folder.trim().is_empty() && settings.save_folders.is_empty() {
                settings.save_folders.push(settings.save_folder.trim().to_string());
            }
        }
        settings.save_folder.clear();
        settings.save_folders.retain(|f| !f.trim().is_empty());
        settings.delay_seconds = settings.delay_seconds.clamp(1, 60);
        settings.scroll_max_height = settings.scroll_max_height.clamp(2_000, 60_000);
        settings.version = SETTINGS_VERSION;
        (settings, upgraded)
    }

    pub fn from_json(s: &str) -> Settings {
        Self::load(s).0
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

pub const MOD_ALT: u32 = 1;
pub const MOD_CTRL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

/// Virtual-key codes and the names used for them in the settings file.
const NAMED_KEYS: [(u32, &str); 26] = [
    (0x2C, "PrintScreen"),
    (0x20, "Space"),
    (0x09, "Tab"),
    (0x0D, "Enter"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x24, "Home"),
    (0x23, "End"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x13, "Pause"),
    (0x91, "ScrollLock"),
    (0xC0, "`"),
    (0xBD, "-"),
    (0xBB, "="),
    (0xDB, "["),
    (0xDD, "]"),
    (0xBA, ";"),
    (0xDE, "'"),
    (0xBC, ","),
    (0xBE, "."),
    (0xBF, "/"),
];

/// Parse a shortcut such as `Ctrl+Shift+2` or `Alt+PrintScreen` into a modifier mask (the
/// `MOD_*` constants, which match Win32) and a virtual-key code. Returns `None` for an empty
/// string (hotkey disabled) or anything unrecognised.
pub fn parse_hotkey(s: &str) -> Option<(u32, u32)> {
    let mut mods = 0;
    let mut key = None;
    for part in s.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let up = part.to_ascii_uppercase();
        match up.as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CTRL,
            "SHIFT" => mods |= MOD_SHIFT,
            "ALT" => mods |= MOD_ALT,
            "WIN" | "SUPER" | "META" => mods |= MOD_WIN,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(key_code(&up)?);
            }
        }
    }
    key.map(|k| (mods, k))
}

fn key_code(name: &str) -> Option<u32> {
    let b = name.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_digit() || b[0].is_ascii_uppercase()) {
        return Some(b[0] as u32);
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    if let Some((vk, _)) = NAMED_KEYS.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)) {
        return Some(*vk);
    }
    Some(match name {
        "PRTSC" | "PRTSCN" | "SNAPSHOT" => 0x2C,
        "RETURN" => 0x0D,
        "ESC" | "ESCAPE" => 0x1B,
        "INS" => 0x2D,
        "DEL" => 0x2E,
        "PGUP" => 0x21,
        "PGDN" => 0x22,
        "BACKTICK" | "GRAVE" => 0xC0,
        "MINUS" => 0xBD,
        "EQUALS" => 0xBB,
        "\\" => 0xDC,
        _ => return None,
    })
}

fn key_name(vk: u32) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        0xDC => Some("\\".into()),
        _ => NAMED_KEYS.iter().find(|(k, _)| *k == vk).map(|(_, n)| n.to_string()),
    }
}

/// The settings-file spelling of a key press, e.g. `Ctrl+Shift+2`. Returns `None` for keys that
/// cannot be a global shortcut: bare modifiers, unknown keys, and ordinary typing keys without
/// Ctrl, Alt or Win (registering those would swallow them in every other program).
pub fn hotkey_name(mods: u32, vk: u32) -> Option<String> {
    let key = key_name(vk)?;
    let standalone = matches!(vk, 0x70..=0x87 | 0x2C | 0x13 | 0x91);
    if mods & (MOD_CTRL | MOD_ALT | MOD_WIN) == 0 && !standalone {
        return None;
    }
    let mut out = String::new();
    for (bit, name) in [(MOD_CTRL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")] {
        if mods & bit != 0 {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(&key);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_hotkeys() {
        assert_eq!(parse_hotkey("Ctrl+Shift+2"), Some((MOD_CTRL | MOD_SHIFT, 0x32)));
        assert_eq!(parse_hotkey("alt + printscreen"), Some((MOD_ALT, 0x2C)));
        assert_eq!(parse_hotkey("F12"), Some((0, 0x7B)));
        assert_eq!(parse_hotkey("Win+Shift+A"), Some((MOD_WIN | MOD_SHIFT, 0x41)));
    }

    #[test]
    fn rejects_empty_and_garbage() {
        assert_eq!(parse_hotkey(""), None);
        assert_eq!(parse_hotkey("Ctrl+Shift"), None);
        assert_eq!(parse_hotkey("Ctrl+A+B"), None);
        assert_eq!(parse_hotkey("Ctrl+Banana"), None);
    }

    #[test]
    fn hotkey_names_round_trip_through_the_parser() {
        for (mods, vk) in [
            (MOD_CTRL | MOD_SHIFT, 0x32),
            (MOD_ALT, 0x2C),
            (0, 0x7B),
            (MOD_WIN | MOD_SHIFT, 0x41),
            (MOD_CTRL | MOD_ALT, 0xBF),
            (MOD_CTRL, 0x25),
        ] {
            let name = hotkey_name(mods, vk).unwrap();
            assert_eq!(parse_hotkey(&name), Some((mods, vk)), "{name}");
        }
        assert_eq!(hotkey_name(MOD_CTRL | MOD_SHIFT, 0x36).unwrap(), "Ctrl+Shift+6");
    }

    #[test]
    fn keys_that_would_hijack_typing_are_refused() {
        assert_eq!(hotkey_name(0, 0x41), None, "a bare letter");
        assert_eq!(hotkey_name(MOD_SHIFT, 0x41), None, "Shift+letter is still typing");
        assert_eq!(hotkey_name(MOD_CTRL, 0x11), None, "a modifier on its own");
        assert!(hotkey_name(0, 0x2C).is_some(), "PrintScreen alone is fine");
    }

    #[test]
    fn partial_settings_file_keeps_defaults() {
        let s = Settings::from_json(r#"{ "version": 2, "esc_copies": false, "hotkeys": { "area": "PrintScreen" } }"#);
        assert!(!s.esc_copies);
        assert_eq!(s.hotkeys.area, "PrintScreen");
        assert_eq!(s.hotkeys.fullscreen, "Ctrl+Shift+1");
        assert_eq!(s.hotkeys.ocr, "Ctrl+Shift+6");
        assert!(s.wheel_zooms);
    }

    #[test]
    fn settings_round_trip() {
        let mut s = Settings::default();
        s.save_folders = vec!["D:\\Shots".into(), "E:\\Backup".into()];
        s.on_close_edited = OnClose::Save;
        let (back, upgraded) = Settings::load(&s.to_json());
        assert_eq!(back, s);
        assert!(!upgraded);
        assert!(s.to_json().contains("\"on_close_edited\": \"save\""));
        assert!(!s.to_json().contains("\"save_folder\""), "the legacy field is never written");
    }

    #[test]
    fn version_1_files_are_upgraded() {
        // Exactly what version 0.1 wrote on first run, plus a custom folder.
        let old = r#"{
            "hotkeys": { "area": "Ctrl+Shift+2" },
            "after_capture": { "open_editor": true, "copy_to_clipboard": false, "save_to_folder": false },
            "save_folder": "D:\\Shots",
            "esc_copies": true
        }"#;
        let (s, upgraded) = Settings::load(old);
        assert!(upgraded);
        assert_eq!(s.version, SETTINGS_VERSION);
        assert!(s.after_capture.save_to_folder, "auto-save becomes the default");
        assert_eq!(s.save_folders, vec!["D:\\Shots".to_string()]);
    }

    #[test]
    fn a_choice_made_in_version_2_is_respected() {
        let (s, upgraded) = Settings::load(r#"{ "version": 2, "after_capture": { "save_to_folder": false } }"#);
        assert!(!upgraded);
        assert!(!s.after_capture.save_to_folder);
    }

    #[test]
    fn after_copy_reads_either_spelling_and_defaults_to_close() {
        assert_eq!(Settings::default().after_copy, AfterCopy::Close);
        assert_eq!(Settings::from_json(r#"{ "version": 2 }"#).after_copy, AfterCopy::Close, "files from before the option existed");
        assert_eq!(Settings::from_json(r#"{ "version": 2, "after_copy": "minimize" }"#).after_copy, AfterCopy::Minimise);
        assert_eq!(Settings::from_json(r#"{ "version": 2, "after_copy": "minimise" }"#).after_copy, AfterCopy::Minimise);
        assert_eq!(Settings::from_json(r#"{ "version": 2, "after_copy": "stay" }"#).after_copy, AfterCopy::Stay);
    }

    #[test]
    fn unreadable_files_fall_back_to_defaults() {
        assert_eq!(Settings::from_json("not json"), Settings::default());
    }
}
