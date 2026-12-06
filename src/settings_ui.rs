//! The settings window. Like the editor it is a self-contained UI: events in, pixels out, and a
//! list of [`SettingsAction`]s for the shell to carry out.
//!
//! It is drawn immediate-mode style: each frame lays out the current page, paints it, and
//! records the clickable rectangles it produced. Input is then matched against those rectangles,
//! so what reacts to a click is by construction what was on screen.

use crate::color::Rgba;
use crate::draw::Canvas;
use crate::font::Fonts;
use crate::geom::{Pt, RectF, RectI};
use crate::input::{Button, Cursor, Event, Key, Mods};
use crate::settings::{hotkey_name, AfterCopy, HotkeyId, Hotkeys, OnClose, Settings};
use crate::theme::{ACCENT, ACCENT_HOT, BAR, BAR_EDGE, BG, FG, FG_DIM, HOVER, ROW_HOVER, WARN};
use crate::update::{describe, UpdateStatus};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Saving,
    Shortcuts,
    Capture,
    About,
}

impl Page {
    pub const ALL: [Page; 5] = [Page::General, Page::Saving, Page::Shortcuts, Page::Capture, Page::About];

    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Saving => "Saving",
            Page::Shortcuts => "Shortcuts",
            Page::Capture => "Capture & editor",
            Page::About => "About",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Autostart,
    OpenEditor,
    CopyAfter,
    SaveAfter,
    EscCopies,
    Lens,
    WheelZooms,
    OcrLineBreaks,
    CheckUpdates,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Id {
    Page(Page),
    Toggle(Toggle),
    OnClose(OnClose),
    AfterCopy(AfterCopy),
    DelayMinus,
    DelayPlus,
    Hotkey(HotkeyId),
    HotkeyClear(HotkeyId),
    ResetHotkeys,
    AddFolder,
    FolderOpen(usize),
    FolderRemove(usize),
    CheckNow,
    GetUpdate,
    ScrollMax(u32),
    Install,
    Uninstall,
}

/// Whether this copy of the app is the installed one, and where it lives.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct InstallState {
    pub installed: bool,
    /// Folder the program is running from, shown under the status line.
    pub location: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsAction {
    /// A setting changed: save [`SettingsUi::settings`] and apply it.
    Changed,
    /// Turn "start with Windows" on or off, then report back with [`SettingsUi::set_autostart`].
    SetAutostart(bool),
    /// Show a folder picker and pass the result to [`SettingsUi::add_folder`].
    PickFolder,
    OpenFolder(String),
    /// Shortcut recording started (true) or ended (false). Global hotkeys must be released while
    /// recording, or pressing one that is already registered would trigger it instead.
    Recording(bool),
    /// Look for a newer build now, then report back with [`SettingsUi::set_update_status`].
    CheckUpdates,
    /// Download and install the available update.
    InstallUpdate,
    /// Copy the app into the user's programs folder and set it to start with Windows.
    Install,
    /// Remove the installed copy.
    Uninstall,
    Close,
}

pub struct SettingsUi {
    fonts: Rc<Fonts>,
    w: i32,
    h: i32,
    scale: f32,
    pub settings: Settings,
    autostart: bool,
    default_folder: String,
    version: String,
    update: UpdateStatus,
    install: InstallState,
    page: Page,
    mouse: Pt,
    hover: Option<Id>,
    pressed: Option<Id>,
    recording: Option<HotkeyId>,
    /// Shown under the shortcut being recorded when the keys pressed cannot be used.
    record_note: Option<&'static str>,
    hotkey_errors: Vec<(HotkeyId, String)>,
    hits: Vec<(Id, RectF)>,
    actions: Vec<SettingsAction>,
}

impl SettingsUi {
    /// `default_folder` is where saves go when the folder list is empty.
    pub fn new(settings: Settings, autostart: bool, default_folder: String, version: &str, fonts: Rc<Fonts>, scale: f32) -> Self {
        let (w, h) = Self::preferred_size(scale);
        Self {
            fonts,
            w,
            h,
            scale,
            settings,
            autostart,
            default_folder,
            version: version.to_string(),
            update: UpdateStatus::Unknown,
            install: InstallState::default(),
            page: Page::General,
            mouse: Pt::new(-1.0, -1.0),
            hover: None,
            pressed: None,
            recording: None,
            record_note: None,
            hotkey_errors: Vec::new(),
            hits: Vec::new(),
            actions: Vec::new(),
        }
    }

    pub fn preferred_size(scale: f32) -> (i32, i32) {
        ((780.0 * scale).round() as i32, (580.0 * scale).round() as i32)
    }

    pub fn resize(&mut self, w: i32, h: i32, scale: f32) {
        self.w = w.max(1);
        self.h = h.max(1);
        self.scale = scale;
    }

    pub fn take_actions(&mut self) -> Vec<SettingsAction> {
        std::mem::take(&mut self.actions)
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn set_page(&mut self, page: Page) {
        self.stop_recording();
        self.page = page;
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn set_autostart(&mut self, on: bool) {
        self.autostart = on;
    }

    /// Shortcuts that could not be registered, with the reason, to show beside them.
    pub fn set_hotkey_errors(&mut self, errors: Vec<(HotkeyId, String)>) {
        self.hotkey_errors = errors;
    }

    pub fn set_update_status(&mut self, status: UpdateStatus) {
        self.update = status;
    }

    pub fn set_install_state(&mut self, state: InstallState) {
        self.install = state;
    }

    pub fn add_folder(&mut self, path: String) {
        let path = path.trim().trim_end_matches(['\\', '/']).to_string();
        if path.is_empty() || self.settings.save_folders.iter().any(|f| f.eq_ignore_ascii_case(&path)) {
            return;
        }
        self.settings.save_folders.push(path);
        self.actions.push(SettingsAction::Changed);
    }

    fn stop_recording(&mut self) {
        if self.recording.take().is_some() {
            self.record_note = None;
            self.actions.push(SettingsAction::Recording(false));
        }
    }

    /// Feed a key press while a shortcut is being recorded. `mods` uses the `MOD_*` bits and
    /// `vk` is the virtual-key code. Returns true if the key was consumed.
    pub fn record_key(&mut self, mods: u32, vk: u32) -> bool {
        let Some(id) = self.recording else { return false };
        match vk {
            // Modifiers on their own: keep waiting for the real key.
            0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5 => {}
            0x1B => self.stop_recording(),
            0x08 | 0x2E if mods == 0 => {
                self.settings.hotkeys.set(id, String::new());
                self.stop_recording();
                self.actions.push(SettingsAction::Changed);
            }
            _ => match hotkey_name(mods, vk) {
                Some(name) => {
                    // A combination can only do one thing: taking it frees whatever had it.
                    for other in HotkeyId::ALL {
                        if other != id && self.settings.hotkeys.get(other).eq_ignore_ascii_case(&name) {
                            self.settings.hotkeys.set(other, String::new());
                        }
                    }
                    self.settings.hotkeys.set(id, name);
                    self.stop_recording();
                    self.actions.push(SettingsAction::Changed);
                }
                None => self.record_note = Some("Combine it with Ctrl, Alt or Win"),
            },
        }
        true
    }

    fn hit(&self, p: Pt) -> Option<Id> {
        // Later rectangles sit on top of earlier ones (a button inside a clickable row).
        self.hits.iter().rev().find(|(_, r)| r.contains(p)).map(|(id, _)| *id)
    }

    pub fn handle(&mut self, ev: Event, _mods: Mods) {
        match ev {
            Event::MouseMove { x, y } => {
                self.mouse = Pt::new(x, y);
                self.hover = self.hit(self.mouse);
            }
            Event::MouseLeave => {
                self.hover = None;
                self.mouse = Pt::new(-1.0, -1.0);
            }
            Event::MouseDown { button: Button::Left, x, y } => {
                self.mouse = Pt::new(x, y);
                self.pressed = self.hit(self.mouse);
                // Clicking anywhere else abandons a recording in progress.
                if let Some(rec) = self.recording {
                    if self.pressed != Some(Id::Hotkey(rec)) {
                        self.stop_recording();
                    }
                }
            }
            Event::MouseUp { button: Button::Left, x, y } => {
                let hit = self.hit(Pt::new(x, y));
                if let (Some(id), true) = (hit, hit == self.pressed) {
                    self.activate(id);
                }
                self.pressed = None;
            }
            Event::KeyDown(Key::Escape) if self.recording.is_none() => self.actions.push(SettingsAction::Close),
            _ => {}
        }
    }

    fn toggle_value(&self, t: Toggle) -> bool {
        let s = &self.settings;
        match t {
            Toggle::Autostart => self.autostart,
            Toggle::OpenEditor => s.after_capture.open_editor,
            Toggle::CopyAfter => s.after_capture.copy_to_clipboard,
            Toggle::SaveAfter => s.after_capture.save_to_folder,
            Toggle::EscCopies => s.esc_copies,
            Toggle::Lens => s.area_lens,
            Toggle::WheelZooms => s.wheel_zooms,
            Toggle::OcrLineBreaks => s.ocr_keep_line_breaks,
            Toggle::CheckUpdates => s.check_updates,
        }
    }

    fn activate(&mut self, id: Id) {
        match id {
            Id::Page(p) => self.set_page(p),
            Id::Toggle(Toggle::Autostart) => self.actions.push(SettingsAction::SetAutostart(!self.autostart)),
            Id::Toggle(t) => {
                let s = &mut self.settings;
                let v = match t {
                    Toggle::OpenEditor => &mut s.after_capture.open_editor,
                    Toggle::CopyAfter => &mut s.after_capture.copy_to_clipboard,
                    Toggle::SaveAfter => &mut s.after_capture.save_to_folder,
                    Toggle::EscCopies => &mut s.esc_copies,
                    Toggle::Lens => &mut s.area_lens,
                    Toggle::WheelZooms => &mut s.wheel_zooms,
                    Toggle::OcrLineBreaks => &mut s.ocr_keep_line_breaks,
                    Toggle::CheckUpdates => &mut s.check_updates,
                    Toggle::Autostart => unreachable!(),
                };
                *v = !*v;
                self.actions.push(SettingsAction::Changed);
            }
            Id::OnClose(v) => {
                if self.settings.on_close_edited != v {
                    self.settings.on_close_edited = v;
                    self.actions.push(SettingsAction::Changed);
                }
            }
            Id::AfterCopy(v) => {
                if self.settings.after_copy != v {
                    self.settings.after_copy = v;
                    self.actions.push(SettingsAction::Changed);
                }
            }
            Id::DelayMinus | Id::DelayPlus => {
                let d = self.settings.delay_seconds as i32 + if id == Id::DelayPlus { 1 } else { -1 };
                let d = d.clamp(1, 10) as u32;
                if d != self.settings.delay_seconds {
                    self.settings.delay_seconds = d;
                    self.actions.push(SettingsAction::Changed);
                }
            }
            Id::Hotkey(h) => {
                if self.recording == Some(h) {
                    self.stop_recording();
                } else {
                    if self.recording.is_none() {
                        self.actions.push(SettingsAction::Recording(true));
                    }
                    self.recording = Some(h);
                    self.record_note = None;
                }
            }
            Id::HotkeyClear(h) => {
                self.settings.hotkeys.set(h, String::new());
                self.actions.push(SettingsAction::Changed);
            }
            Id::ResetHotkeys => {
                self.settings.hotkeys = Hotkeys::default();
                self.actions.push(SettingsAction::Changed);
            }
            Id::AddFolder => self.actions.push(SettingsAction::PickFolder),
            Id::ScrollMax(px) => {
                if self.settings.scroll_max_height != px {
                    self.settings.scroll_max_height = px;
                    self.actions.push(SettingsAction::Changed);
                }
            }
            Id::CheckNow => {
                self.update = UpdateStatus::Checking;
                self.actions.push(SettingsAction::CheckUpdates);
            }
            Id::GetUpdate => self.actions.push(SettingsAction::InstallUpdate),
            Id::Install => self.actions.push(SettingsAction::Install),
            Id::Uninstall => self.actions.push(SettingsAction::Uninstall),
            Id::FolderOpen(i) => {
                let path = self.settings.save_folders.get(i).cloned().unwrap_or_else(|| self.default_folder.clone());
                self.actions.push(SettingsAction::OpenFolder(path));
            }
            Id::FolderRemove(i) => {
                if i < self.settings.save_folders.len() {
                    self.settings.save_folders.remove(i);
                    self.actions.push(SettingsAction::Changed);
                }
            }
        }
    }

    /// Names and rectangles of everything clickable in the last rendered frame. For tests and
    /// tooling that need to drive the window without hard-coding its layout.
    pub fn targets(&self) -> Vec<(String, RectF)> {
        self.hits.iter().map(|(id, r)| (format!("{id:?}"), *r)).collect()
    }

    pub fn cursor(&self) -> Cursor {
        if self.hit(self.mouse).is_some() {
            Cursor::Hand
        } else {
            Cursor::Arrow
        }
    }

    // ---- painting -------------------------------------------------------------------------

    pub fn render(&mut self, buf: &mut [u8]) {
        if buf.len() != self.w as usize * self.h as usize * 4 {
            return;
        }
        let mut cv = Canvas::new(buf, self.w, self.h);
        let mut hits = Vec::new();
        self.paint(&mut cv, &mut hits);
        self.hits = hits;
        // The layout may have moved under a stationary mouse (page switch, list growth).
        self.hover = self.hit(self.mouse);
    }

    fn hot(&self, id: Id) -> bool {
        self.hover == Some(id) && (self.pressed.is_none() || self.pressed == Some(id))
    }

    fn paint(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>) {
        let s = self.scale;
        let f = &*self.fonts;
        cv.fill(RectI::new(0, 0, self.w, self.h), BG);

        let side = (190.0 * s).round();
        cv.fill(RectI::new(0, 0, side as i32, self.h), BAR);
        cv.fill(RectI::new(side as i32 - 1, 0, 1, self.h), BAR_EDGE);
        let mut y = 18.0 * s;
        for p in Page::ALL {
            let r = RectF::new(10.0 * s, y, side - 20.0 * s, 34.0 * s);
            let active = self.page == p;
            if active {
                cv.rounded_rect(r, 7.0 * s, HOVER);
            } else if self.hot(Id::Page(p)) {
                cv.rounded_rect(r, 7.0 * s, Rgba::rgb(0x2F, 0x32, 0x39));
            }
            cv.text(f, r.x + 12.0 * s, r.y + 22.0 * s, p.label(), 13.5 * s, active, if active { FG } else { FG_DIM });
            hits.push((Id::Page(p), r));
            y += 38.0 * s;
        }

        let mut l = Layout { x: side + 30.0 * s, w: self.w as f32 - side - 60.0 * s, y: 22.0 * s };
        cv.text(f, l.x, l.y + 22.0 * s, self.page.label(), 19.0 * s, true, FG);
        l.y += 48.0 * s;
        match self.page {
            Page::General => self.page_general(cv, hits, &mut l),
            Page::Saving => self.page_saving(cv, hits, &mut l),
            Page::Shortcuts => self.page_shortcuts(cv, hits, &mut l),
            Page::Capture => self.page_capture(cv, hits, &mut l),
            Page::About => self.page_about(cv, hits, &mut l),
        }
    }

    fn page_general(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, l: &mut Layout) {
        self.section(cv, l, "After each capture");
        self.toggle(cv, hits, l, Toggle::OpenEditor, "Open the editor", "Annotate, crop and measure before sharing.");
        self.toggle(cv, hits, l, Toggle::CopyAfter, "Copy to the clipboard", "Ready to paste the moment you let go.");
        self.toggle(cv, hits, l, Toggle::SaveAfter, "Save automatically", "Every capture is written to your screenshot folders.");
        let a = &self.settings.after_capture;
        if !a.open_editor && !a.copy_to_clipboard && !a.save_to_folder {
            self.note(cv, l, "With all three off, a capture has no visible result.", WARN);
        }

        self.section(cv, l, "Closing the editor");
        self.toggle(cv, hits, l, Toggle::EscCopies, "Esc copies the picture before closing", "");
        let options = [(OnClose::Ask, "Ask"), (OnClose::Save, "Save"), (OnClose::Discard, "Don't save")];
        let segs: Vec<(Id, &str, bool)> =
            options.iter().map(|(v, label)| (Id::OnClose(*v), *label, self.settings.on_close_edited == *v)).collect();
        self.choice(cv, hits, l, "When an edited picture has not been saved", &segs);
        let options = [(AfterCopy::Stay, "Stay open"), (AfterCopy::Minimise, "Minimise"), (AfterCopy::Close, "Close")];
        let segs: Vec<(Id, &str, bool)> =
            options.iter().map(|(v, label)| (Id::AfterCopy(*v), *label, self.settings.after_copy == *v)).collect();
        self.choice(cv, hits, l, "After copying with Ctrl+C", &segs);

        self.section(cv, l, "Startup");
        self.toggle(cv, hits, l, Toggle::Autostart, "Start with Windows", "");
    }

    fn page_saving(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, l: &mut Layout) {
        let s = self.scale;
        let f = &*self.fonts;
        self.section(cv, l, "Screenshot folders");
        self.note(cv, l, "A saved picture is written to every folder in this list.", FG_DIM);
        l.y += 6.0 * s;

        let folders = &self.settings.save_folders;
        let rows: Vec<(String, Option<usize>)> = if folders.is_empty() {
            vec![(self.default_folder.clone(), None)]
        } else {
            folders.iter().cloned().enumerate().map(|(i, p)| (p, Some(i))).collect()
        };
        for (path, index) in rows {
            let r = RectF::new(l.x, l.y, l.w, 40.0 * s);
            cv.rounded_rect(r, 7.0 * s, ROW_HOVER);
            let mut right = r.right() - 8.0 * s;
            if let Some(i) = index {
                right = self.small_button(cv, hits, right, r, "Remove", Id::FolderRemove(i));
            }
            right = self.small_button(cv, hits, right, r, "Open", Id::FolderOpen(index.unwrap_or(0)));
            let mut text_w = right - r.x - 24.0 * s;
            if index.is_none() {
                let tag = "default";
                let tw = f.measure(tag, 11.0 * s, false) + 14.0 * s;
                let tr = RectF::new(right - tw - 4.0 * s, r.y + 10.0 * s, tw, 20.0 * s);
                cv.rounded_rect(tr, 10.0 * s, HOVER);
                cv.text(f, tr.x + 7.0 * s, tr.y + 14.0 * s, tag, 11.0 * s, false, FG_DIM);
                text_w -= tw + 10.0 * s;
            }
            let shown = elide_middle(f, &path, 13.0 * s, text_w);
            cv.text(f, r.x + 12.0 * s, r.y + 25.0 * s, &shown, 13.0 * s, false, FG);
            l.y += 46.0 * s;
        }
        l.y += 4.0 * s;
        let label = "Add folder…";
        let bw = f.measure(label, 13.0 * s, true) + 32.0 * s;
        let r = RectF::new(l.x, l.y, bw, 32.0 * s);
        self.button(cv, hits, r, label, Id::AddFolder, true);
        l.y += 52.0 * s;

        self.section(cv, l, "File names");
        self.note(cv, l, "Pictures are named by date and time, for example", FG_DIM);
        self.note(cv, l, "Cropmark 2026-11-27 14.03.22.png", FG);
        self.note(cv, l, "You can give a picture its own name when saving it from the editor.", FG_DIM);
    }

    fn page_shortcuts(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, l: &mut Layout) {
        let s = self.scale;
        let f = &*self.fonts;
        self.note(cv, l, "Click a shortcut, then press the new keys. Backspace clears it, Esc cancels.", FG_DIM);
        l.y += 10.0 * s;
        for id in HotkeyId::ALL {
            let value = self.settings.hotkeys.get(id);
            let recording = self.recording == Some(id);
            let row = RectF::new(l.x, l.y, l.w, 40.0 * s);
            cv.text(f, row.x, row.y + 25.0 * s, id.label(), 13.5 * s, false, FG);

            let bw = 190.0 * s;
            let clear_w = 30.0 * s;
            let key = RectF::new(row.right() - bw - clear_w, row.y + 4.0 * s, bw, 32.0 * s);
            if recording {
                cv.rounded_rect(key.inflate(1.5 * s), 8.0 * s, ACCENT);
            }
            cv.rounded_rect(key, 7.0 * s, if self.hot(Id::Hotkey(id)) && !recording { HOVER } else { BAR });
            let (text, color) = if recording {
                ("Press the new shortcut…".to_string(), FG)
            } else if value.trim().is_empty() {
                ("Not set".to_string(), FG_DIM)
            } else {
                (value.clone(), FG)
            };
            let tw = f.measure(&text, 13.0 * s, false);
            cv.text_clipped(f, key.to_i(), key.x + (key.w - tw) * 0.5, key.y + 21.0 * s, &text, 13.0 * s, false, color);
            hits.push((Id::Hotkey(id), key));

            if !recording && !value.trim().is_empty() {
                let c = RectF::new(key.right() + 4.0 * s, key.y + 3.0 * s, 26.0 * s, 26.0 * s);
                let hot = self.hot(Id::HotkeyClear(id));
                if hot {
                    cv.rounded_rect(c, 6.0 * s, HOVER);
                }
                let (m, d) = (c.center(), 4.5 * s);
                let col = if hot { FG } else { FG_DIM };
                cv.line(m.offset(-d, -d), m.offset(d, d), 1.6 * s, col);
                cv.line(m.offset(-d, d), m.offset(d, -d), 1.6 * s, col);
                hits.push((Id::HotkeyClear(id), c));
            }
            l.y += 42.0 * s;

            let note = if recording {
                self.record_note.map(|n| n.to_string())
            } else {
                self.hotkey_errors.iter().find(|(e, _)| *e == id).map(|(_, msg)| msg.clone())
            };
            if let Some(note) = note {
                let tw = f.measure(&note, 11.5 * s, false);
                cv.text(f, key.right() - tw, l.y + 8.0 * s, &note, 11.5 * s, false, WARN);
                l.y += 20.0 * s;
            }
        }
        l.y += 14.0 * s;
        let label = "Restore defaults";
        let bw = f.measure(label, 13.0 * s, false) + 32.0 * s;
        self.button(cv, hits, RectF::new(l.x, l.y, bw, 32.0 * s), label, Id::ResetHotkeys, false);
    }

    fn page_capture(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, l: &mut Layout) {
        let s = self.scale;
        let f = &*self.fonts;
        self.section(cv, l, "Capture");
        self.toggle(cv, hits, l, Toggle::Lens, "Magnifier while selecting an area", "Shows the exact pixel, its position and its colour. L toggles it.");

        // Stepper for the capture delay.
        let row = RectF::new(l.x - 10.0 * s, l.y, l.w + 20.0 * s, 44.0 * s);
        cv.text(f, l.x, row.y + 27.0 * s, "Delay before a delayed capture", 13.5 * s, false, FG);
        let b = 30.0 * s;
        let plus = RectF::new(l.x + l.w - b, row.y + 7.0 * s, b, b);
        let value = RectF::new(plus.x - 58.0 * s, plus.y, 58.0 * s, b);
        let minus = RectF::new(value.x - b, plus.y, b, b);
        for (r, id, sign) in [(minus, Id::DelayMinus, "−"), (plus, Id::DelayPlus, "+")] {
            cv.rounded_rect(r, 7.0 * s, if self.hot(id) { HOVER } else { BAR });
            let tw = f.measure(sign, 16.0 * s, false);
            cv.text(f, r.x + (r.w - tw) * 0.5, r.y + 21.0 * s, sign, 16.0 * s, false, FG);
            hits.push((id, r));
        }
        let text = format!("{} s", self.settings.delay_seconds);
        let tw = f.measure(&text, 13.5 * s, false);
        cv.text(f, value.x + (value.w - tw) * 0.5, value.y + 20.0 * s, &text, 13.5 * s, false, FG);
        l.y += 48.0 * s;

        let current = self.settings.scroll_max_height;
        let lengths = [(10_000u32, "10,000 px"), (20_000, "20,000 px"), (40_000, "40,000 px")];
        let segs: Vec<(Id, &str, bool)> = lengths.iter().map(|(px, label)| (Id::ScrollMax(*px), *label, current == *px)).collect();
        self.choice(cv, hits, l, "Longest scrolling capture", &segs);

        self.section(cv, l, "Editor");
        self.toggle(cv, hits, l, Toggle::WheelZooms, "Mouse wheel zooms", "When off, the wheel scrolls and Ctrl+wheel zooms.");

        self.section(cv, l, "Text recognition");
        self.toggle(cv, hits, l, Toggle::OcrLineBreaks, "Keep line breaks", "When off, recognised lines are joined into one paragraph.");
    }

    fn page_about(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, l: &mut Layout) {
        let s = self.scale;
        let f = &*self.fonts;
        let icon = RectF::new(l.x, l.y, 56.0 * s, 56.0 * s);
        // The app icon, drawn into its own little buffer and then placed.
        let size = icon.w.round() as i32;
        let mut px = vec![0u8; (size * size * 4) as usize];
        crate::icons::draw_app_icon(&mut Canvas::new(&mut px, size, size), size);
        blit_alpha(cv, &px, size, icon.x.round() as i32, icon.y.round() as i32);
        cv.text(f, icon.right() + 16.0 * s, icon.y + 24.0 * s, "Cropmark", 20.0 * s, true, FG);
        cv.text(f, icon.right() + 16.0 * s, icon.y + 46.0 * s, &format!("Version {}", self.version), 13.0 * s, false, FG_DIM);
        l.y += 78.0 * s;

        self.section(cv, l, "Updates");
        self.toggle(cv, hits, l, Toggle::CheckUpdates, "Check for updates automatically", "Looks for a newer build at startup and once a day. Nothing is installed without you.");
        let (text, color) = match &self.update {
            UpdateStatus::Unknown => ("Not checked yet.".to_string(), FG_DIM),
            UpdateStatus::Checking => ("Checking…".to_string(), FG_DIM),
            UpdateStatus::UpToDate => ("You have the latest version.".to_string(), FG),
            UpdateStatus::Available(info) => (format!("Version {} is available.", describe(&info.version, info.build)), FG),
            UpdateStatus::Installing(version) => (format!("Downloading and installing version {version}…"), FG),
            UpdateStatus::Failed(why) => (format!("Could not check: {why}"), WARN),
        };
        let row = RectF::new(l.x, l.y + 4.0 * s, l.w, 34.0 * s);
        let mut right = row.right();
        let checking = matches!(self.update, UpdateStatus::Checking | UpdateStatus::Installing(_));
        if !checking {
            let label = "Check now";
            let bw = f.measure(label, 13.0 * s, false) + 28.0 * s;
            self.button(cv, hits, RectF::new(right - bw, row.y, bw, 32.0 * s), label, Id::CheckNow, false);
            right -= bw + 8.0 * s;
        }
        if matches!(self.update, UpdateStatus::Available(_)) {
            let label = "Install update";
            let bw = f.measure(label, 13.0 * s, true) + 28.0 * s;
            self.button(cv, hits, RectF::new(right - bw, row.y, bw, 32.0 * s), label, Id::GetUpdate, true);
            right -= bw + 8.0 * s;
        }
        let shown = elide_middle(f, &text, 13.0 * s, right - l.x - 8.0 * s);
        cv.text(f, l.x, row.y + 21.0 * s, &shown, 13.0 * s, false, color);
        l.y += 56.0 * s;

        self.section(cv, l, "Installation");
        let row = RectF::new(l.x, l.y + 2.0 * s, l.w, 34.0 * s);
        let (label, id, primary, text) = if self.install.installed {
            ("Uninstall", Id::Uninstall, false, "Installed. Starts with Windows and is in the Start menu.".to_string())
        } else {
            ("Install", Id::Install, true, "Not installed: running from where the file was saved.".to_string())
        };
        let bw = f.measure(label, 13.0 * s, primary) + 28.0 * s;
        self.button(cv, hits, RectF::new(row.right() - bw, row.y, bw, 32.0 * s), label, id, primary);
        let shown = elide_middle(f, &text, 13.0 * s, row.w - bw - 16.0 * s);
        cv.text(f, l.x, row.y + 21.0 * s, &shown, 13.0 * s, false, FG);
        l.y += 40.0 * s;
        if !self.install.location.is_empty() {
            let where_ = elide_middle(f, &self.install.location, 11.5 * s, l.w);
            cv.text(f, l.x, l.y + 10.0 * s, &where_, 11.5 * s, false, FG_DIM);
            l.y += 22.0 * s;
        }
        l.y += 8.0 * s;

        self.section(cv, l, "About");
        self.note(cv, l, "A fast, lightweight screenshot and annotation tool.", FG);
        self.note(cv, l, "Settings are stored in %APPDATA%\\Cropmark\\settings.json", FG_DIM);
    }

    // ---- row helpers ----------------------------------------------------------------------

    fn section(&self, cv: &mut Canvas, l: &mut Layout, title: &str) {
        let s = self.scale;
        l.y += 6.0 * s;
        cv.text(&self.fonts, l.x, l.y + 14.0 * s, title, 11.5 * s, true, FG_DIM);
        l.y += 26.0 * s;
    }

    fn note(&self, cv: &mut Canvas, l: &mut Layout, text: &str, color: Rgba) {
        let s = self.scale;
        cv.text(&self.fonts, l.x, l.y + 14.0 * s, text, 12.5 * s, false, color);
        l.y += 22.0 * s;
    }

    fn toggle(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, l: &mut Layout, t: Toggle, label: &str, desc: &str) {
        let s = self.scale;
        let f = &*self.fonts;
        let h = if desc.is_empty() { 40.0 * s } else { 54.0 * s };
        let row = RectF::new(l.x - 10.0 * s, l.y, l.w + 20.0 * s, h);
        let id = Id::Toggle(t);
        if self.hot(id) {
            cv.rounded_rect(row, 8.0 * s, ROW_HOVER);
        }
        if desc.is_empty() {
            cv.text(f, l.x, row.y + 25.0 * s, label, 13.5 * s, false, FG);
        } else {
            cv.text(f, l.x, row.y + 22.0 * s, label, 13.5 * s, false, FG);
            cv.text(f, l.x, row.y + 41.0 * s, desc, 11.5 * s, false, FG_DIM);
        }
        let on = self.toggle_value(t);
        let (tw, th) = (38.0 * s, 22.0 * s);
        let track = RectF::new(l.x + l.w - tw, row.y + (h - th) * 0.5, tw, th);
        cv.rounded_rect(track, th * 0.5, if on { ACCENT } else { HOVER });
        let knob_x = if on { track.right() - th * 0.5 } else { track.x + th * 0.5 };
        cv.circle(Pt::new(knob_x, track.y + th * 0.5), th * 0.5 - 3.0 * s, Rgba::WHITE);
        hits.push((id, row));
        l.y += h + 2.0 * s;
    }

    fn choice(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, l: &mut Layout, label: &str, options: &[(Id, &str, bool)]) {
        let s = self.scale;
        let f = &*self.fonts;
        let row = RectF::new(l.x, l.y, l.w, 44.0 * s);
        cv.text(f, l.x, row.y + 27.0 * s, label, 13.5 * s, false, FG);
        let h = 30.0 * s;
        let widths: Vec<f32> = options.iter().map(|(_, t, _)| (f.measure(t, 13.0 * s, false) + 26.0 * s).round()).collect();
        let total: f32 = widths.iter().sum();
        let track = RectF::new(row.right() - total - 4.0 * s, row.y + 7.0 * s, total + 4.0 * s, h);
        cv.rounded_rect(track, 8.0 * s, BAR);
        let mut x = track.x + 2.0 * s;
        for ((id, text, selected), w) in options.iter().zip(widths) {
            let r = RectF::new(x, track.y + 2.0 * s, w, h - 4.0 * s);
            if *selected {
                cv.rounded_rect(r, 6.0 * s, ACCENT);
            } else if self.hot(*id) {
                cv.rounded_rect(r, 6.0 * s, HOVER);
            }
            let tw = f.measure(text, 13.0 * s, false);
            cv.text(f, r.x + (r.w - tw) * 0.5, r.y + 18.0 * s, text, 13.0 * s, false, if *selected { Rgba::WHITE } else { FG });
            hits.push((*id, r));
            x += w;
        }
        l.y += 48.0 * s;
    }

    fn button(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, r: RectF, label: &str, id: Id, primary: bool) {
        let s = self.scale;
        let f = &*self.fonts;
        let hot = self.hot(id);
        let bg = match (primary, hot) {
            (true, false) => ACCENT,
            (true, true) => ACCENT_HOT,
            (false, false) => BAR,
            (false, true) => HOVER,
        };
        cv.rounded_rect(r, 7.0 * s, bg);
        let tw = f.measure(label, 13.0 * s, primary);
        cv.text(f, r.x + (r.w - tw) * 0.5, r.y + r.h * 0.5 + 4.5 * s, label, 13.0 * s, primary, if primary { Rgba::WHITE } else { FG });
        hits.push((id, r));
    }

    /// A compact text button right-aligned at `right` inside `row`. Returns its left edge.
    fn small_button(&self, cv: &mut Canvas, hits: &mut Vec<(Id, RectF)>, right: f32, row: RectF, label: &str, id: Id) -> f32 {
        let s = self.scale;
        let f = &*self.fonts;
        let w = (f.measure(label, 12.5 * s, false) + 20.0 * s).round();
        let r = RectF::new(right - w, row.y + 6.0 * s, w, row.h - 12.0 * s);
        let hot = self.hot(id);
        cv.rounded_rect(r, 6.0 * s, if hot { HOVER } else { BAR });
        cv.text(f, r.x + 10.0 * s, r.y + r.h * 0.5 + 4.5 * s, label, 12.5 * s, false, if hot { FG } else { FG_DIM });
        hits.push((id, r));
        r.x - 6.0 * s
    }
}

struct Layout {
    x: f32,
    w: f32,
    y: f32,
}

/// Shorten `text` to fit `max_w` by replacing its middle with an ellipsis, which keeps both the
/// drive and the final folder of a long path readable.
pub fn elide_middle(fonts: &Fonts, text: &str, px: f32, max_w: f32) -> String {
    if fonts.measure(text, px, false) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len().saturating_sub(1);
    while keep > 2 {
        let head = keep / 2;
        let tail = keep - head;
        let s: String = chars[..head].iter().chain(['…'].iter()).chain(chars[chars.len() - tail..].iter()).collect();
        if fonts.measure(&s, px, false) <= max_w {
            return s;
        }
        keep -= 1;
    }
    "…".to_string()
}

/// Composite a premultiplied BGRA square onto the canvas.
fn blit_alpha(cv: &mut Canvas, src: &[u8], size: i32, x: i32, y: i32) {
    for row in 0..size {
        for col in 0..size {
            let (dx, dy) = (x + col, y + row);
            if dx < 0 || dy < 0 || dx >= cv.w || dy >= cv.h {
                continue;
            }
            let s = ((row * size + col) * 4) as usize;
            let a = src[s + 3] as u32;
            if a == 0 {
                continue;
            }
            let d = (dy as usize * cv.w as usize + dx as usize) * 4;
            for c in 0..3 {
                cv.buf[d + c] = (src[s + c] as u32 + cv.buf[d + c] as u32 * (255 - a) / 255).min(255) as u8;
            }
            cv.buf[d + 3] = 255;
        }
    }
}
