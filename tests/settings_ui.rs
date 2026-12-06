//! Behavioural tests for the settings window, driven by clicking what it actually drew.

use cropmark::font::Fonts;
use cropmark::input::{Button, Event, Key, Mods};
use cropmark::settings::{AfterCopy, HotkeyId, OnClose, Settings, MOD_ALT, MOD_CTRL, MOD_SHIFT};
use cropmark::settings_ui::{InstallState, Page, SettingsAction, SettingsUi};
use cropmark::update::{UpdateInfo, UpdateStatus};
use std::rc::Rc;

struct Rig {
    ui: SettingsUi,
    buf: Vec<u8>,
}

impl Rig {
    fn new(settings: Settings) -> Option<Rig> {
        let fonts = Rc::new(Fonts::load_system()?);
        let (w, h) = SettingsUi::preferred_size(1.0);
        let mut ui = SettingsUi::new(settings, false, "C:\\Users\\me\\Pictures\\Screenshots".into(), "0.2.0", fonts, 1.0);
        ui.resize(w, h, 1.0);
        let mut rig = Rig { ui, buf: vec![0; (w * h * 4) as usize] };
        rig.ui.render(&mut rig.buf);
        Some(rig)
    }

    fn page(&mut self, page: Page) {
        self.ui.set_page(page);
        self.ui.render(&mut self.buf);
        self.ui.take_actions();
    }

    /// Click the control whose debug name is `name`, then redraw as the real window would.
    fn click(&mut self, name: &str) -> Vec<SettingsAction> {
        let targets = self.ui.targets();
        let (_, r) = targets.iter().find(|(n, _)| n == name).unwrap_or_else(|| {
            panic!("no control named {name}; have {:?}", targets.iter().map(|(n, _)| n).collect::<Vec<_>>())
        });
        let c = r.center();
        self.ui.handle(Event::MouseMove { x: c.x, y: c.y }, Mods::NONE);
        self.ui.handle(Event::MouseDown { button: Button::Left, x: c.x, y: c.y }, Mods::NONE);
        self.ui.handle(Event::MouseUp { button: Button::Left, x: c.x, y: c.y }, Mods::NONE);
        self.ui.render(&mut self.buf);
        self.ui.take_actions()
    }
}

#[test]
fn toggles_flip_their_setting_and_report_a_change() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    assert!(rig.ui.settings.after_capture.save_to_folder, "auto-save is on by default");
    assert_eq!(rig.click("Toggle(SaveAfter)"), vec![SettingsAction::Changed]);
    assert!(!rig.ui.settings.after_capture.save_to_folder);
    assert_eq!(rig.click("Toggle(CopyAfter)"), vec![SettingsAction::Changed]);
    assert!(rig.ui.settings.after_capture.copy_to_clipboard);
}

#[test]
fn the_close_behaviour_is_a_three_way_choice() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    assert_eq!(rig.click("OnClose(Save)"), vec![SettingsAction::Changed]);
    assert_eq!(rig.ui.settings.on_close_edited, OnClose::Save);
    assert!(rig.click("OnClose(Save)").is_empty(), "choosing the current option changes nothing");
    rig.click("OnClose(Discard)");
    assert_eq!(rig.ui.settings.on_close_edited, OnClose::Discard);
}

#[test]
fn start_with_windows_is_requested_not_assumed() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    // The registry is the source of truth, so the window asks and waits to be told the outcome.
    assert_eq!(rig.click("Toggle(Autostart)"), vec![SettingsAction::SetAutostart(true)]);
    rig.ui.set_autostart(true);
    rig.ui.render(&mut rig.buf);
    assert_eq!(rig.click("Toggle(Autostart)"), vec![SettingsAction::SetAutostart(false)]);
}

#[test]
fn a_shortcut_is_recorded_from_the_next_key_press() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    rig.page(Page::Shortcuts);
    assert_eq!(rig.click("Hotkey(Area)"), vec![SettingsAction::Recording(true)]);
    assert!(rig.ui.is_recording());

    assert!(rig.ui.record_key(MOD_CTRL, 0x11), "a modifier alone keeps waiting");
    assert!(rig.ui.is_recording());
    assert!(rig.ui.record_key(0, 0x41), "a bare letter is refused");
    assert!(rig.ui.is_recording());
    assert_eq!(rig.ui.settings.hotkeys.area, "Ctrl+Shift+2");

    rig.ui.record_key(MOD_CTRL | MOD_ALT, 0x41);
    assert!(!rig.ui.is_recording());
    assert_eq!(rig.ui.settings.hotkeys.area, "Ctrl+Alt+A");
    assert_eq!(rig.ui.take_actions(), vec![SettingsAction::Recording(false), SettingsAction::Changed]);
}

#[test]
fn taking_a_combination_frees_the_shortcut_that_had_it() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    rig.page(Page::Shortcuts);
    rig.click("Hotkey(Ocr)");
    rig.ui.record_key(MOD_CTRL | MOD_SHIFT, 0x31);
    assert_eq!(rig.ui.settings.hotkeys.ocr, "Ctrl+Shift+1");
    assert_eq!(rig.ui.settings.hotkeys.fullscreen, "", "one combination cannot do two things");
}

#[test]
fn recording_can_be_cancelled_or_used_to_clear() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    rig.page(Page::Shortcuts);
    rig.click("Hotkey(Window)");
    rig.ui.record_key(0, 0x1B);
    assert!(!rig.ui.is_recording());
    assert_eq!(rig.ui.settings.hotkeys.window, "Ctrl+Shift+3");
    assert_eq!(rig.ui.take_actions(), vec![SettingsAction::Recording(false)]);

    rig.click("Hotkey(Window)");
    rig.ui.record_key(0, 0x08);
    assert_eq!(rig.ui.settings.hotkeys.window, "");

    // The x button clears without recording, and "Restore defaults" brings everything back.
    rig.ui.render(&mut rig.buf);
    rig.ui.take_actions();
    assert_eq!(rig.click("HotkeyClear(Repeat)"), vec![SettingsAction::Changed]);
    assert_eq!(rig.ui.settings.hotkeys.repeat_area, "");
    rig.click("ResetHotkeys");
    assert_eq!(rig.ui.settings.hotkeys, Settings::default().hotkeys);
    assert_eq!(*rig.ui.settings.hotkeys.get(HotkeyId::Ocr), "Ctrl+Shift+6");
}

#[test]
fn folders_can_be_added_once_and_removed() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    rig.page(Page::Saving);
    // With no folders configured the default is listed and can be opened but not removed.
    assert!(rig.ui.targets().iter().all(|(n, _)| !n.starts_with("FolderRemove")));
    assert_eq!(rig.click("FolderOpen(0)"), vec![SettingsAction::OpenFolder("C:\\Users\\me\\Pictures\\Screenshots".into())]);

    assert_eq!(rig.click("AddFolder"), vec![SettingsAction::PickFolder]);
    rig.ui.add_folder("D:\\Shots\\".into());
    rig.ui.add_folder("d:\\shots".into());
    rig.ui.add_folder("E:\\Backup".into());
    assert_eq!(rig.ui.settings.save_folders, vec!["D:\\Shots".to_string(), "E:\\Backup".to_string()]);
    rig.ui.render(&mut rig.buf);
    rig.ui.take_actions();

    assert_eq!(rig.click("FolderRemove(0)"), vec![SettingsAction::Changed]);
    assert_eq!(rig.ui.settings.save_folders, vec!["E:\\Backup".to_string()]);
}

#[test]
fn check_now_asks_the_shell_to_look_for_an_update() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    rig.page(Page::About);
    assert_eq!(rig.click("CheckNow"), vec![SettingsAction::CheckUpdates]);
    // While checking there is nothing to click a second time.
    assert!(rig.ui.targets().iter().all(|(n, _)| n != "CheckNow"));
    assert_eq!(rig.click("Toggle(CheckUpdates)"), vec![SettingsAction::Changed]);
    assert!(!rig.ui.settings.check_updates);
}

#[test]
fn escape_closes_the_window_unless_a_shortcut_is_being_recorded() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    rig.ui.handle(Event::KeyDown(Key::Escape), Mods::NONE);
    assert_eq!(rig.ui.take_actions(), vec![SettingsAction::Close]);
    rig.page(Page::Shortcuts);
    rig.click("Hotkey(Area)");
    rig.ui.handle(Event::KeyDown(Key::Escape), Mods::NONE);
    assert!(rig.ui.take_actions().is_empty(), "Esc belongs to the recorder here");
}

#[test]
fn an_available_update_can_be_installed_from_the_about_page() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    rig.page(Page::About);
    assert!(rig.ui.targets().iter().all(|(n, _)| n != "GetUpdate"), "nothing to install until an update is known");
    rig.ui.set_update_status(UpdateStatus::Available(UpdateInfo { version: "9.0.0".into(), build: 3, ..Default::default() }));
    rig.ui.render(&mut rig.buf);
    assert_eq!(rig.click("GetUpdate"), vec![SettingsAction::InstallUpdate]);
    // While it downloads there is nothing to press twice.
    rig.ui.set_update_status(UpdateStatus::Installing("9.0.0 (build 3)".into()));
    rig.ui.render(&mut rig.buf);
    assert!(rig.ui.targets().iter().all(|(n, _)| n != "GetUpdate" && n != "CheckNow"));
}

#[test]
fn the_about_page_offers_install_or_uninstall_to_match_the_state() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    rig.page(Page::About);
    assert_eq!(rig.click("Install"), vec![SettingsAction::Install]);
    assert!(rig.ui.targets().iter().all(|(n, _)| n != "Uninstall"));
    rig.ui.set_install_state(InstallState { installed: true, location: "C:\\Users\\me\\AppData\\Local\\Programs\\Cropmark".into() });
    rig.ui.render(&mut rig.buf);
    assert_eq!(rig.click("Uninstall"), vec![SettingsAction::Uninstall]);
    assert!(rig.ui.targets().iter().all(|(n, _)| n != "Install"));
}

#[test]
fn what_happens_after_copying_is_a_three_way_choice() {
    let Some(mut rig) = Rig::new(Settings::default()) else { return };
    assert_eq!(rig.ui.settings.after_copy, AfterCopy::Close);
    assert_eq!(rig.click("AfterCopy(Minimise)"), vec![SettingsAction::Changed]);
    assert_eq!(rig.ui.settings.after_copy, AfterCopy::Minimise);
    rig.click("AfterCopy(Stay)");
    assert_eq!(rig.ui.settings.after_copy, AfterCopy::Stay);
    assert!(rig.click("AfterCopy(Stay)").is_empty(), "choosing the current option changes nothing");
}
