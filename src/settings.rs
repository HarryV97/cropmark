//! User settings, stored as JSON. Every field has a default so a partial or older file still loads.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hotkeys {
    pub area: String,
    pub fullscreen: String,
    pub window: String,
    pub repeat_area: String,
    pub delayed_fullscreen: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            fullscreen: "Ctrl+Shift+1".into(),
            area: "Ctrl+Shift+2".into(),
            window: "Ctrl+Shift+3".into(),
            repeat_area: "Ctrl+Shift+4".into(),
            delayed_fullscreen: "Ctrl+Shift+5".into(),
        }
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
        Self { open_editor: true, copy_to_clipboard: false, save_to_folder: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub hotkeys: Hotkeys,
    pub after_capture: AfterCapture,
    /// Folder for quick-save. Empty means the user's `Pictures\Screenshots`.
    pub save_folder: String,
    /// Esc in the editor copies the image before closing, so a capture is never lost by accident.
    pub esc_copies: bool,
    /// Show the magnifier while selecting an area.
    pub area_lens: bool,
    /// Plain mouse wheel zooms the editor. When off it scrolls and Ctrl+wheel zooms.
    pub wheel_zooms: bool,
    /// Seconds to wait for a delayed capture.
    pub delay_seconds: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkeys: Hotkeys::default(),
            after_capture: AfterCapture::default(),
            save_folder: String::new(),
            esc_copies: true,
            area_lens: true,
            wheel_zooms: true,
            delay_seconds: 3,
        }
    }
}

impl Settings {
    pub fn from_json(s: &str) -> Settings {
        serde_json::from_str(s).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

pub const MOD_ALT: u32 = 1;
pub const MOD_CTRL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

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
    Some(match name {
        "PRINTSCREEN" | "PRTSC" | "PRTSCN" | "SNAPSHOT" => 0x2C,
        "SPACE" => 0x20,
        "TAB" => 0x09,
        "ENTER" | "RETURN" => 0x0D,
        "ESC" | "ESCAPE" => 0x1B,
        "INSERT" | "INS" => 0x2D,
        "DELETE" | "DEL" => 0x2E,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" | "PGUP" => 0x21,
        "PAGEDOWN" | "PGDN" => 0x22,
        "LEFT" => 0x25,
        "UP" => 0x26,
        "RIGHT" => 0x27,
        "DOWN" => 0x28,
        "PAUSE" => 0x13,
        "SCROLLLOCK" => 0x91,
        "`" | "BACKTICK" | "GRAVE" => 0xC0,
        "-" | "MINUS" => 0xBD,
        "=" | "EQUALS" => 0xBB,
        "[" => 0xDB,
        "]" => 0xDD,
        ";" => 0xBA,
        "'" => 0xDE,
        "," => 0xBC,
        "." => 0xBE,
        "/" => 0xBF,
        "\\" => 0xDC,
        _ => return None,
    })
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
    fn partial_settings_file_keeps_defaults() {
        let s = Settings::from_json(r#"{ "esc_copies": false, "hotkeys": { "area": "PrintScreen" } }"#);
        assert!(!s.esc_copies);
        assert_eq!(s.hotkeys.area, "PrintScreen");
        assert_eq!(s.hotkeys.fullscreen, "Ctrl+Shift+1");
        assert!(s.wheel_zooms);
    }

    #[test]
    fn settings_round_trip() {
        let s = Settings::default();
        assert_eq!(Settings::from_json(&s.to_json()), s);
    }
}
