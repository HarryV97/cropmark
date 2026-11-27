//! Headless renderer: drives the editor and the capture overlay with scripted input and writes
//! PNG frames to `out/`, so UI changes can be reviewed without a Windows machine.
//!
//!     cargo run --example frames [-- <scale>]

use cropmark::color::Rgba;
use cropmark::draw::Canvas;
use cropmark::editor::{Editor, Tool};
use cropmark::encode::{encode_png, PngSpeed};
use cropmark::font::Fonts;
use cropmark::geom::{RectF, RectI};
use cropmark::image::Image;
use cropmark::input::{Button, Event, Key, Mods};
use cropmark::overlay::Overlay;
use cropmark::settings::Settings;
use cropmark::settings_ui::{Page, SettingsUi};
use cropmark::update::{UpdateInfo, UpdateStatus};
use std::rc::Rc;

/// A stand-in for a real screen capture: wallpaper, a light app window and a dark one.
fn fake_screen(fonts: &Fonts, w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let t = (x + y) as f32 / (w + h) as f32;
            let i = ((y * w + x) * 4) as usize;
            img.data[i] = (150.0 + 70.0 * t) as u8;
            img.data[i + 1] = (90.0 + 40.0 * (1.0 - t)) as u8;
            img.data[i + 2] = (60.0 + 90.0 * t) as u8;
            img.data[i + 3] = 255;
        }
    }
    let (iw, ih) = (w as i32, h as i32);
    let mut cv = Canvas::new(&mut img.data, iw, ih);
    let win = RectF::new(60.0, 50.0, w as f32 * 0.55, h as f32 * 0.7);
    cv.rounded_rect(win.inflate(1.0), 9.0, Rgba::rgba(0, 0, 0, 60));
    cv.rounded_rect(win, 8.0, Rgba::rgb(250, 250, 252));
    cv.fill(RectI::new(win.x as i32, win.y as i32 + 38, win.w as i32, 1), Rgba::rgb(225, 226, 230));
    cv.text(fonts, win.x + 18.0, win.y + 25.0, "Quarterly report — Draft", 14.0, true, Rgba::rgb(40, 42, 48));
    let lines = [
        "Revenue grew 18% over the previous quarter, driven by the",
        "new subscription tier and stronger retention in Europe.",
        "Account number: 4539 1488 0343 6467",
        "Contact: finance@example.com",
        "Churn fell to 2.1%, the lowest figure since launch.",
    ];
    for (i, l) in lines.iter().enumerate() {
        cv.text(fonts, win.x + 18.0, win.y + 78.0 + i as f32 * 26.0, l, 14.0, false, Rgba::rgb(60, 63, 72));
    }
    cv.rounded_rect(RectF::new(win.x + 18.0, win.y + 220.0, 120.0, 34.0), 6.0, Rgba::rgb(0x2F, 0x7C, 0xF6));
    cv.text(fonts, win.x + 46.0, win.y + 242.0, "Export", 14.0, true, Rgba::WHITE);
    cv.rounded_rect(RectF::new(win.x + 150.0, win.y + 220.0, 120.0, 34.0), 6.0, Rgba::rgb(232, 233, 238));
    cv.text(fonts, win.x + 181.0, win.y + 242.0, "Cancel", 14.0, false, Rgba::rgb(60, 63, 72));

    let dark = RectF::new(w as f32 * 0.5, h as f32 * 0.42, w as f32 * 0.44, h as f32 * 0.5);
    cv.rounded_rect(dark, 8.0, Rgba::rgb(30, 31, 36));
    let code = ["fn main() {", "    let shot = capture();", "    editor.open(shot);", "}"];
    for (i, l) in code.iter().enumerate() {
        cv.text(fonts, dark.x + 18.0, dark.y + 34.0 + i as f32 * 24.0, l, 14.0, false, Rgba::rgb(170, 220, 160));
    }
    img
}

fn save(name: &str, buf: &[u8], w: i32, h: i32) {
    std::fs::create_dir_all("out").unwrap();
    let img = Image::from_bgra(w as u32, h as u32, buf.to_vec());
    std::fs::write(format!("out/{name}.png"), encode_png(&img, PngSpeed::Fast).unwrap()).unwrap();
    println!("wrote out/{name}.png");
}

struct Rig {
    ed: Editor,
    w: i32,
    h: i32,
    buf: Vec<u8>,
}

impl Rig {
    fn frame(&mut self, name: &str) {
        self.ed.render(&mut self.buf);
        save(name, &self.buf, self.w, self.h);
    }
    fn mv(&mut self, x: f32, y: f32) {
        self.ed.handle(Event::MouseMove { x, y }, Mods::NONE);
    }
    fn drag(&mut self, a: (f32, f32), b: (f32, f32)) {
        self.drag_with(a, b, Mods::NONE);
    }
    fn drag_with(&mut self, a: (f32, f32), b: (f32, f32), mods: Mods) {
        self.ed.handle(Event::MouseMove { x: a.0, y: a.1 }, mods);
        self.ed.handle(Event::MouseDown { button: Button::Left, x: a.0, y: a.1 }, mods);
        // Intermediate moves matter for freehand strokes.
        for i in 1..=12 {
            let t = i as f32 / 12.0;
            self.ed.handle(Event::MouseMove { x: a.0 + (b.0 - a.0) * t, y: a.1 + (b.1 - a.1) * t }, mods);
        }
        self.ed.handle(Event::MouseUp { button: Button::Left, x: b.0, y: b.1 }, mods);
    }
    fn click(&mut self, x: f32, y: f32) {
        self.drag((x, y), (x, y));
    }
    fn key(&mut self, k: Key) {
        self.ed.handle(Event::KeyDown(k), Mods::NONE);
        self.ed.handle(Event::KeyUp(k), Mods::NONE);
    }
    fn typed(&mut self, s: &str) {
        for c in s.chars() {
            self.ed.handle(Event::Text(c), Mods::NONE);
        }
    }
}

fn main() {
    let scale: f32 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let fonts = Rc::new(Fonts::load_system().expect("no system font found"));
    let shot = fake_screen(&fonts, 1100, 640);

    // ---- editor ----
    let (w, h) = Editor::preferred_size(shot.w, shot.h, scale);
    let mut rig = Rig { ed: Editor::new(shot.clone(), fonts.clone(), scale), w, h, buf: vec![0; (w * h * 4) as usize] };
    rig.ed.resize(w, h, scale);
    rig.mv(400.0, 300.0);
    rig.frame("01-editor-fresh");

    // Image origin in view space, so the script can aim at things in the fake screen.
    let top = (46.0 * scale).round();
    let bottom = (34.0 * scale).round();
    let ox = ((w as f32 - shot.w as f32) * 0.5).round();
    let oy = (top + (h as f32 - top - bottom - shot.h as f32) * 0.5).round();
    let at = |x: f32, y: f32| (ox + x, oy + y);

    rig.ed.set_tool(Tool::Rect);
    rig.drag(at(70.0, 262.0), at(204.0, 312.0));
    rig.ed.set_tool(Tool::Arrow);
    rig.drag(at(380.0, 380.0), at(215.0, 300.0));
    rig.ed.set_tool(Tool::Blur);
    rig.drag(at(190.0, 162.0), at(400.0, 186.0));
    rig.ed.set_tool(Tool::Pixelate);
    rig.drag(at(140.0, 188.0), at(330.0, 212.0));
    rig.ed.set_tool(Tool::Highlight);
    rig.drag(at(78.0, 123.0), at(260.0, 124.0));
    rig.ed.set_tool(Tool::Counter);
    rig.click(at(60.0, 270.0).0, at(60.0, 270.0).1);
    rig.click(at(600.0, 250.0).0, at(600.0, 250.0).1);
    rig.ed.set_tool(Tool::Text);
    let p = at(390.0, 395.0);
    rig.click(p.0, p.1);
    rig.typed("Click here to export");
    rig.frame("02-editor-text-editing");
    rig.key(Key::Enter);
    rig.ed.set_tool(Tool::Oval);
    rig.drag(at(560.0, 300.0), at(820.0, 370.0));
    rig.ed.set_tool(Tool::Pen);
    rig.drag(at(640.0, 520.0), at(900.0, 560.0));
    rig.ed.set_tool(Tool::Line);
    rig.drag_with(at(580.0, 590.0), at(960.0, 600.0), Mods::SHIFT);
    rig.ed.set_tool(Tool::Measure);
    rig.drag(at(78.0, 270.0), at(198.0, 270.0));
    rig.mv(p.0 + 300.0, p.1 - 200.0);
    rig.frame("03-editor-annotated");

    // Hover a toolbar button for the tooltip, select an item for handles.
    rig.ed.set_tool(Tool::Select);
    let c = at(690.0, 300.0);
    rig.click(c.0, c.1);
    rig.mv((8.0 + 36.0 * 9.0 + 17.0) * scale, 23.0 * scale);
    rig.frame("04-editor-selection-tooltip");
    rig.key(Key::Escape);

    // Marquee, then crop to it.
    rig.drag(at(40.0, 30.0), at(700.0, 470.0));
    rig.frame("05-editor-marquee");
    rig.key(Key::Enter);
    rig.frame("06-editor-cropped");
    rig.ed.undo();

    // Spotlight and the keyboard ruler.
    rig.ed.set_tool(Tool::Spotlight);
    rig.drag(at(60.0, 50.0), at(665.0, 320.0));
    rig.key(Key::Escape);
    rig.mv(at(120.0, 285.0).0, at(120.0, 285.0).1);
    rig.key(Key::Right);
    rig.frame("07-editor-spotlight-ruler");
    rig.key(Key::Escape);

    // Zoomed right in for pixel inspection.
    let z = at(96.0, 292.0);
    for _ in 0..7 {
        rig.ed.handle(Event::Wheel { delta: 1.0, x: z.0, y: z.1 }, Mods::NONE);
    }
    rig.mv(z.0 + 40.0, z.1 + 20.0);
    rig.frame("08-editor-zoomed");

    // Closing with unsaved edits asks for a name.
    rig.ed.handle(Event::KeyDown(Key::Char('1')), Mods::CTRL);
    rig.ed.set_name("Cropmark 2026-11-27 14.03.22");
    rig.ed.set_save_hint("Pictures\\Screenshots and 1 more folder");
    rig.ed.request_close();
    for c in "export button bug".chars() {
        rig.ed.handle(Event::Text(c), Mods::NONE);
    }
    rig.frame("13-editor-save-prompt");
    rig.key(Key::Escape);
    rig.ed.take_actions();

    // What copy/save would produce.
    rig.ed.handle(Event::KeyDown(Key::Char('1')), Mods::CTRL);
    let out = rig.ed.output_image();
    std::fs::write("out/09-export.png", encode_png(&out, PngSpeed::Small).unwrap()).unwrap();
    println!("wrote out/09-export.png ({}x{})", out.w, out.h);

    // ---- overlay ----
    let (sw, sh) = (shot.w as i32, shot.h as i32);
    let windows = vec![RectI::new(550, 268, 484, 320), RectI::new(60, 50, 605, 448)];
    let mut ov = Overlay::new(shot.clone(), vec![RectI::new(0, 0, sw, sh)], windows, fonts.clone(), scale, true);
    let mut buf = vec![0u8; shot.data.len()];
    ov.handle(Event::MouseMove { x: 300.0, y: 200.0 }, Mods::NONE);
    ov.render(&mut buf);
    save("10-overlay-idle", &buf, sw, sh);
    ov.handle(Event::MouseDown { button: Button::Left, x: 300.0, y: 200.0 }, Mods::NONE);
    for i in 1..=10 {
        ov.handle(Event::MouseMove { x: 300.0 + i as f32 * 32.0, y: 200.0 + i as f32 * 21.0 }, Mods::NONE);
        ov.render(&mut buf);
    }
    save("11-overlay-dragging", &buf, sw, sh);
    ov.handle(Event::KeyDown(Key::Escape), Mods::NONE);

    let mut ov = Overlay::new(shot.clone(), vec![RectI::new(0, 0, sw, sh)], vec![RectI::new(550, 268, 484, 320)], fonts, scale, true);
    ov.handle(Event::MouseMove { x: 700.0, y: 400.0 }, Mods::NONE);
    ov.handle(Event::KeyDown(Key::Space), Mods::NONE);
    ov.render(&mut buf);
    save("12-overlay-window-mode", &buf, sw, sh);

    // ---- settings window ----
    let (w, h) = SettingsUi::preferred_size(scale);
    let mut settings = Settings::default();
    settings.save_folders = vec!["D:\\Screenshots".into(), "C:\\Users\\alex\\OneDrive\\Work\\Bug reports\\2026\\Screenshots".into()];
    let fonts = Rc::new(Fonts::load_system().unwrap());
    let mut ui = SettingsUi::new(settings, true, "C:\\Users\\alex\\Pictures\\Screenshots".into(), "0.2.0 (build 14)", fonts, scale);
    ui.resize(w, h, scale);
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for (page, name) in [
        (Page::General, "14-settings-general"),
        (Page::Saving, "15-settings-saving"),
        (Page::Shortcuts, "16-settings-shortcuts"),
        (Page::Capture, "17-settings-capture"),
        (Page::About, "18-settings-about"),
    ] {
        ui.set_page(page);
        if page == Page::Shortcuts {
            ui.set_hotkey_errors(vec![(cropmark::settings::HotkeyId::Window, "Already used by another program".into())]);
        }
        if page == Page::About {
            ui.set_update_status(UpdateStatus::Available(UpdateInfo { version: "0.3.0".into(), build: 21, ..Default::default() }));
        }
        ui.render(&mut buf);
        ui.handle(Event::MouseMove { x: 420.0 * scale, y: 148.0 * scale }, Mods::NONE);
        ui.render(&mut buf);
        save(name, &buf, w, h);
    }
}
