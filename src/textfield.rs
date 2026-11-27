//! A single-line text input, used wherever the UI asks for a short piece of text.

use crate::color::Rgba;
use crate::draw::Canvas;
use crate::font::Fonts;
use crate::geom::{Pt, RectF};
use crate::input::Key;

const MAX_CHARS: usize = 120;

#[derive(Clone, Debug)]
pub struct TextField {
    text: String,
    /// Caret position in characters.
    caret: usize,
    /// The whole text is selected, as when a field first opens: typing replaces it.
    all_selected: bool,
}

impl TextField {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_string(), caret: text.chars().count(), all_selected: !text.is_empty() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map_or(self.text.len(), |(b, _)| b)
    }

    fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.all_selected = false;
    }

    pub fn insert(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        if self.all_selected {
            self.clear();
        }
        if self.text.chars().count() >= MAX_CHARS {
            return;
        }
        let at = self.byte_at(self.caret);
        self.text.insert(at, c);
        self.caret += 1;
    }

    /// Handle an editing key. Returns false if the key is not one a text field uses.
    pub fn key(&mut self, key: Key) -> bool {
        let count = self.text.chars().count();
        match key {
            Key::Backspace | Key::Delete if self.all_selected => self.clear(),
            Key::Backspace => {
                if self.caret > 0 {
                    let at = self.byte_at(self.caret - 1);
                    self.text.remove(at);
                    self.caret -= 1;
                }
            }
            Key::Delete => {
                if self.caret < count {
                    let at = self.byte_at(self.caret);
                    self.text.remove(at);
                }
            }
            // Arrow keys collapse a selection to the matching end, as every text box does.
            Key::Left | Key::Home if self.all_selected => self.caret = 0,
            Key::Right | Key::End if self.all_selected => self.caret = count,
            Key::Left => self.caret = self.caret.saturating_sub(1),
            Key::Right => self.caret = (self.caret + 1).min(count),
            Key::Home => self.caret = 0,
            Key::End => self.caret = count,
            _ => return false,
        }
        self.all_selected = false;
        true
    }

    /// Draw the field into `r`: a rounded box, the text, and either a selection or a caret.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, cv: &mut Canvas, fonts: &Fonts, r: RectF, px: f32, scale: f32, fg: Rgba, bg: Rgba, accent: Rgba) {
        cv.rounded_rect(r.inflate(1.5 * scale), 6.0 * scale, accent);
        cv.rounded_rect(r, 5.0 * scale, bg);
        let lm = fonts.line_metrics(px, false);
        let pad = 9.0 * scale;
        let baseline = r.y + (r.h - (lm.ascent + lm.descent)) * 0.5 + lm.ascent;
        let clip = RectF::new(r.x + pad * 0.5, r.y, r.w - pad, r.h).to_i();
        // Keep the caret in view when the text is wider than the box.
        let before: String = self.text.chars().take(self.caret).collect();
        let caret_x = fonts.measure(&before, px, false);
        let room = r.w - pad * 2.0;
        let shift = (caret_x - room).max(0.0);
        let x = r.x + pad - shift;
        if self.all_selected && !self.text.is_empty() {
            let w = fonts.measure(&self.text, px, false).min(room + shift);
            let sel = RectF::new(x - 2.0 * scale, r.y + 5.0 * scale, w + 4.0 * scale, r.h - 10.0 * scale);
            cv.rounded_rect(RectF::new(sel.x.max(r.x + 2.0), sel.y, sel.w.min(r.w - 4.0), sel.h), 3.0 * scale, accent.with_alpha(110));
        }
        cv.text_clipped(fonts, clip, x, baseline, &self.text, px, false, fg);
        if !self.all_selected {
            let cx = (x + caret_x).round();
            cv.line(Pt::new(cx, r.y + 6.0 * scale), Pt::new(cx, r.bottom() - 6.0 * scale), (1.5 * scale).max(1.0), fg);
        }
    }
}

/// Turn whatever the user typed into a name Windows will accept for a file (without extension).
/// Returns an empty string if nothing usable is left.
pub fn sanitize_file_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    // A typed ".png" would otherwise end up doubled.
    if out.to_ascii_lowercase().ends_with(".png") {
        out.truncate(out.len() - 4);
    }
    // Windows silently strips trailing dots and spaces, which makes files that are hard to open.
    let out = out.trim().trim_end_matches(['.', ' ']).to_string();
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        format!("{out}_")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_into_a_fresh_field_replaces_the_suggestion() {
        let mut f = TextField::new("Cropmark 2026-11-27 14.03.22");
        for c in "login bug".chars() {
            f.insert(c);
        }
        assert_eq!(f.text(), "login bug");
    }

    #[test]
    fn an_arrow_key_keeps_the_suggestion_and_lets_it_be_extended() {
        let mut f = TextField::new("shot");
        assert!(f.key(Key::End));
        f.insert('!');
        assert_eq!(f.text(), "shot!");
        f.key(Key::Home);
        f.insert('>');
        assert_eq!(f.text(), ">shot!");
    }

    #[test]
    fn editing_keys_work_mid_text_and_on_multibyte_characters() {
        let mut f = TextField::new("");
        for c in "añb".chars() {
            f.insert(c);
        }
        f.key(Key::Left);
        f.key(Key::Backspace);
        assert_eq!(f.text(), "ab");
        f.key(Key::Home);
        f.key(Key::Delete);
        assert_eq!(f.text(), "b");
        assert!(!f.key(Key::Enter), "Enter belongs to whoever owns the field");
    }

    #[test]
    fn backspace_on_a_selected_suggestion_clears_it() {
        let mut f = TextField::new("suggested");
        f.key(Key::Backspace);
        assert_eq!(f.text(), "");
    }

    #[test]
    fn file_names_are_made_safe_for_windows() {
        assert_eq!(sanitize_file_name("  login: bug? <v2>  "), "login bug v2");
        assert_eq!(sanitize_file_name("report.png"), "report");
        assert_eq!(sanitize_file_name("trailing dots..."), "trailing dots");
        assert_eq!(sanitize_file_name("a/b\\c"), "abc");
        assert_eq!(sanitize_file_name("con"), "con_");
        assert_eq!(sanitize_file_name("COM1"), "COM1_");
        assert_eq!(sanitize_file_name("command"), "command");
        assert_eq!(sanitize_file_name(" ?? "), "");
    }
}
