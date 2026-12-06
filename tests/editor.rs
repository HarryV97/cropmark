//! Behavioural tests for the editor, driven through the same event API the Windows shell uses.

use cropmark::color::Rgba;
use cropmark::doc::Shape;
use cropmark::editor::{scan_extent, Action, Editor, Tool};
use cropmark::font::Fonts;
use cropmark::geom::{Pt, RectF, RectI};
use cropmark::image::Image;
use cropmark::input::{Button, Event, Key, Mods};
use cropmark::settings::{AfterCopy, OnClose};
use std::rc::Rc;

const W: i32 = 900;
const H: i32 = 600;

/// A 400 x 300 white image shown at 100%, so image (0,0) sits at a known view position.
fn editor() -> Option<(Editor, Pt)> {
    let fonts = Rc::new(Fonts::load_system()?);
    let mut ed = Editor::new(Image::filled(400, 300, Rgba::WHITE), fonts, 1.0);
    ed.resize(W, H, 1.0);
    assert_eq!(ed.zoom(), 1.0);
    // Canvas is the window minus a 46 px toolbar and a 34 px bottom bar.
    let origin = Pt::new((W as f32 - 400.0) / 2.0, 46.0 + (H as f32 - 80.0 - 300.0) / 2.0);
    Some((ed, origin))
}

fn drag(ed: &mut Editor, o: Pt, from: (f32, f32), to: (f32, f32)) {
    let (ax, ay, bx, by) = (o.x + from.0, o.y + from.1, o.x + to.0, o.y + to.1);
    ed.handle(Event::MouseMove { x: ax, y: ay }, Mods::NONE);
    ed.handle(Event::MouseDown { button: Button::Left, x: ax, y: ay }, Mods::NONE);
    ed.handle(Event::MouseMove { x: (ax + bx) / 2.0, y: (ay + by) / 2.0 }, Mods::NONE);
    ed.handle(Event::MouseMove { x: bx, y: by }, Mods::NONE);
    ed.handle(Event::MouseUp { button: Button::Left, x: bx, y: by }, Mods::NONE);
}

fn key(ed: &mut Editor, k: Key, mods: Mods) {
    ed.handle(Event::KeyDown(k), mods);
    ed.handle(Event::KeyUp(k), mods);
}

#[test]
fn drawing_adds_an_item_and_undo_redo_round_trips() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Rect);
    drag(&mut ed, o, (50.0, 40.0), (150.0, 120.0));
    assert_eq!(ed.doc.items.len(), 1);
    assert_eq!(ed.doc.items[0].shape, Shape::Rect { r: RectF::new(50.0, 40.0, 100.0, 80.0) });
    assert_eq!(ed.selection(), Some(0), "a new shape stays selected so it can be adjusted");

    key(&mut ed, Key::Char('Z'), Mods::CTRL);
    assert!(ed.doc.items.is_empty());
    key(&mut ed, Key::Char('Y'), Mods::CTRL);
    assert_eq!(ed.doc.items.len(), 1);
    key(&mut ed, Key::Char('Z'), Mods::CTRL);
    key(&mut ed, Key::Char('Z'), Mods::CTRL_SHIFT);
    assert_eq!(ed.doc.items.len(), 1, "Ctrl+Shift+Z redoes too");
}

#[test]
fn a_click_without_a_drag_draws_nothing_and_leaves_no_undo_step() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    drag(&mut ed, o, (300.0, 200.0), (300.0, 200.0));
    assert_eq!(ed.doc.items.len(), 1);
    key(&mut ed, Key::Char('Z'), Mods::CTRL);
    assert!(ed.doc.items.is_empty(), "the stray click must not have consumed an undo step");
}

#[test]
fn the_selected_shape_can_be_moved_resized_and_deleted() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Rect);
    drag(&mut ed, o, (50.0, 40.0), (150.0, 120.0));
    // Drag by the top edge: moves the whole rectangle.
    drag(&mut ed, o, (80.0, 40.0), (100.0, 70.0));
    assert_eq!(ed.doc.items[0].shape, Shape::Rect { r: RectF::new(70.0, 70.0, 100.0, 80.0) });
    // Drag the bottom-right handle: resizes.
    drag(&mut ed, o, (170.0, 150.0), (200.0, 200.0));
    assert_eq!(ed.doc.items[0].shape, Shape::Rect { r: RectF::new(70.0, 70.0, 130.0, 130.0) });
    assert_eq!(ed.doc.items.len(), 1, "adjusting must not start a second shape");

    key(&mut ed, Key::Delete, Mods::NONE);
    assert!(ed.doc.items.is_empty());
    key(&mut ed, Key::Char('Z'), Mods::CTRL);
    assert_eq!(ed.doc.items.len(), 1);
}

#[test]
fn shift_constrains_lines_to_45_degrees() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Line);
    let (ax, ay, bx, by) = (o.x + 50.0, o.y + 50.0, o.x + 250.0, o.y + 62.0);
    ed.handle(Event::MouseDown { button: Button::Left, x: ax, y: ay }, Mods::SHIFT);
    ed.handle(Event::MouseMove { x: bx, y: by }, Mods::SHIFT);
    ed.handle(Event::MouseUp { button: Button::Left, x: bx, y: by }, Mods::SHIFT);
    match &ed.doc.items[0].shape {
        Shape::Line { a, b } => assert!((a.y - b.y).abs() < 0.01, "expected a level line, got {a:?} -> {b:?}"),
        other => panic!("unexpected shape {other:?}"),
    }
}

#[test]
fn text_tool_types_edits_and_commits() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Text);
    drag(&mut ed, o, (60.0, 60.0), (60.0, 60.0));
    assert!(ed.is_editing_text());
    for c in "Helo".chars() {
        ed.handle(Event::Text(c), Mods::NONE);
    }
    // While typing, letters are text and must not switch tools.
    key(&mut ed, Key::Char('R'), Mods::NONE);
    assert_eq!(ed.tool(), Tool::Text);
    key(&mut ed, Key::Left, Mods::NONE);
    ed.handle(Event::Text('l'), Mods::NONE);
    key(&mut ed, Key::Enter, Mods::NONE);
    assert!(!ed.is_editing_text());
    assert!(matches!(&ed.doc.items[0].shape, Shape::Text { text, .. } if text == "Hello"));

    key(&mut ed, Key::Char('Z'), Mods::CTRL);
    assert!(ed.doc.items.is_empty(), "the whole text entry is one undo step");
}

#[test]
fn abandoning_empty_text_leaves_nothing_behind() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Text);
    drag(&mut ed, o, (60.0, 60.0), (60.0, 60.0));
    key(&mut ed, Key::Escape, Mods::NONE);
    assert!(ed.doc.items.is_empty());
    assert!(ed.take_actions().is_empty(), "Esc while typing must not close the editor");
}

#[test]
fn counters_number_themselves() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Counter);
    for x in [50.0, 120.0, 190.0] {
        drag(&mut ed, o, (x, 80.0), (x, 80.0));
    }
    let ns: Vec<u32> = ed
        .doc
        .items
        .iter()
        .filter_map(|it| match it.shape {
            Shape::Counter { n, .. } => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(ns, vec![1, 2, 3]);
}

#[test]
fn marquee_then_enter_crops_and_undo_restores() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Select);
    drag(&mut ed, o, (100.0, 50.0), (300.0, 200.0));
    assert_eq!(ed.marquee(), Some(RectF::new(100.0, 50.0, 200.0, 150.0)));
    key(&mut ed, Key::Enter, Mods::NONE);
    assert_eq!(ed.doc.crop, Some(RectI::new(100, 50, 200, 150)));
    let out = ed.output_image();
    assert_eq!((out.w, out.h), (200, 150));
    key(&mut ed, Key::Char('Z'), Mods::CTRL);
    assert_eq!(ed.doc.crop, None);
}

#[test]
fn copy_with_a_marquee_copies_only_that_region() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Select);
    drag(&mut ed, o, (10.0, 10.0), (110.0, 60.0));
    ed.after_copy = AfterCopy::Stay;
    key(&mut ed, Key::Char('C'), Mods::CTRL);
    let actions = ed.take_actions();
    assert!(matches!(actions.as_slice(), [Action::Copy(img)] if (img.w, img.h) == (100, 50)));
}

#[test]
fn by_default_copying_is_the_last_step_and_closes_the_editor() {
    let Some((mut ed, _)) = editor() else { return };
    key(&mut ed, Key::Char('C'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Copy(_), Action::Close]));
}

#[test]
fn copying_can_minimise_or_leave_the_editor_alone_instead() {
    let Some((mut ed, _)) = editor() else { return };
    ed.after_copy = AfterCopy::Minimise;
    key(&mut ed, Key::Char('C'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Copy(_), Action::Minimise]));

    ed.after_copy = AfterCopy::Stay;
    key(&mut ed, Key::Char('C'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Copy(_)]));
}

#[test]
fn the_copy_button_finishes_the_same_way_as_the_shortcut() {
    let Some((mut ed, _)) = editor() else { return };
    ed.after_copy = AfterCopy::Minimise;
    // Second button from the right in the toolbar.
    let (x, y) = (W as f32 - 8.0 - 34.0 - 36.0 + 17.0, 23.0);
    ed.handle(Event::MouseMove { x, y }, Mods::NONE);
    ed.handle(Event::MouseDown { button: Button::Left, x, y }, Mods::NONE);
    ed.handle(Event::MouseUp { button: Button::Left, x, y }, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Copy(_), Action::Minimise]));
}

#[test]
fn copy_then_close_still_offers_to_save_edits_first() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_name("shot");
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    key(&mut ed, Key::Char('C'), Mods::CTRL);
    // Copied straight away; the close waits for the answer about the unsaved edits.
    assert!(matches!(ed.take_actions().as_slice(), [Action::Copy(_)]));
    assert!(ed.is_prompt_open());
    key(&mut ed, Key::Enter, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }, Action::Close] if name == "shot"));
}

#[test]
fn escape_closes_whatever_the_copy_setting_says() {
    let Some((mut ed, _)) = editor() else { return };
    ed.after_copy = AfterCopy::Minimise;
    key(&mut ed, Key::Escape, Mods::NONE);
    // One copy, then a close: the copy setting applies to Ctrl+C, not to Esc.
    assert!(matches!(ed.take_actions().as_slice(), [Action::Copy(_), Action::Close]));
}

#[test]
fn escape_on_an_untouched_capture_copies_and_closes() {
    let Some((mut ed, _)) = editor() else { return };
    key(&mut ed, Key::Escape, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Copy(_), Action::Close]));
}

#[test]
fn escape_can_be_set_to_close_without_copying() {
    let Some((mut ed, _)) = editor() else { return };
    ed.esc_copies = false;
    key(&mut ed, Key::Escape, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Close]));
}

#[test]
fn closing_an_edited_picture_offers_to_save_it_under_a_name() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_name("Cropmark 2026-11-27 14.03.22");
    ed.mark_saved(); // the raw capture was auto-saved
    ed.set_tool(Tool::Rect);
    drag(&mut ed, o, (50.0, 40.0), (150.0, 120.0));
    assert!(ed.has_unsaved_changes());
    assert_eq!(ed.title(), "Cropmark 2026-11-27 14.03.22 •");

    key(&mut ed, Key::Escape, Mods::NONE);
    assert_eq!(ed.selection(), None, "first Esc only deselects");
    assert!(ed.take_actions().is_empty());

    key(&mut ed, Key::Escape, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Copy(_)]), "copied, but not closed yet");
    assert!(ed.is_prompt_open());

    // Typing replaces the suggested name; Enter saves and closes.
    for c in "login bug".chars() {
        ed.handle(Event::Text(c), Mods::NONE);
    }
    // Letters typed into the name must not reach the tools behind the panel.
    assert_eq!(ed.tool(), Tool::Rect);
    key(&mut ed, Key::Enter, Mods::NONE);
    let actions = ed.take_actions();
    match actions.as_slice() {
        [Action::Save { img, name }, Action::Close] => {
            assert_eq!(name, "login bug");
            assert_eq!((img.w, img.h), (400, 300));
        }
        _ => panic!("expected save then close, got {} actions", actions.len()),
    }
    assert!(!ed.has_unsaved_changes());
}

#[test]
fn a_second_escape_at_the_save_question_leaves_without_saving() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    key(&mut ed, Key::Escape, Mods::NONE);
    key(&mut ed, Key::Escape, Mods::NONE);
    assert!(ed.is_prompt_open());
    ed.take_actions();
    key(&mut ed, Key::Escape, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Close]));
}

#[test]
fn keep_editing_dismisses_the_question_and_changes_nothing() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_close();
    assert!(ed.is_prompt_open());
    // A click outside the panel means "not now".
    ed.handle(Event::MouseDown { button: Button::Left, x: 5.0, y: 60.0 }, Mods::NONE);
    ed.handle(Event::MouseUp { button: Button::Left, x: 5.0, y: 60.0 }, Mods::NONE);
    assert!(!ed.is_prompt_open());
    assert!(ed.take_actions().is_empty());
    assert_eq!(ed.doc.items.len(), 1);
}

#[test]
fn the_close_behaviour_can_be_always_save_or_never_ask() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_name("shot");
    ed.on_close = OnClose::Save;
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_close();
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }, Action::Close] if name == "shot"));

    let Some((mut ed, o)) = editor() else { return };
    ed.on_close = OnClose::Discard;
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_close();
    assert!(matches!(ed.take_actions().as_slice(), [Action::Close]));
}

#[test]
fn saving_first_means_closing_asks_nothing() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_name("shot");
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    key(&mut ed, Key::Char('S'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }] if name == "shot"));
    assert_eq!(ed.title(), "shot");
    ed.request_close();
    assert!(matches!(ed.take_actions().as_slice(), [Action::Close]));

    // A further edit makes it ask again.
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    key(&mut ed, Key::Char('S'), Mods::CTRL);
    drag(&mut ed, o, (200.0, 50.0), (300.0, 90.0));
    ed.take_actions();
    ed.request_close();
    assert!(ed.is_prompt_open());
}

#[test]
fn a_save_writes_the_whole_picture_even_with_a_marquee() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Select);
    drag(&mut ed, o, (10.0, 10.0), (110.0, 60.0));
    key(&mut ed, Key::Char('S'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { img, .. }] if (img.w, img.h) == (400, 300)));
}

#[test]
fn a_name_windows_would_reject_is_cleaned_and_an_empty_one_keeps_the_old_name() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_name("original");
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_close();
    for c in "a/b:c?.png".chars() {
        ed.handle(Event::Text(c), Mods::NONE);
    }
    key(&mut ed, Key::Enter, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }, Action::Close] if name == "abc"));

    let Some((mut ed, o)) = editor() else { return };
    ed.set_name("original");
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_close();
    key(&mut ed, Key::Backspace, Mods::NONE);
    key(&mut ed, Key::Enter, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }, Action::Close] if name == "original"));
}

#[test]
fn ocr_uses_the_marquee_when_there_is_one() {
    let Some((mut ed, o)) = editor() else { return };
    key(&mut ed, Key::Char('T'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Ocr(img)] if (img.w, img.h) == (400, 300)));
    ed.set_tool(Tool::Select);
    drag(&mut ed, o, (10.0, 10.0), (110.0, 60.0));
    key(&mut ed, Key::Char('T'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Ocr(img)] if (img.w, img.h) == (100, 50)));
}

#[test]
fn annotations_appear_in_the_exported_image() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Line);
    drag(&mut ed, o, (20.0, 150.0), (380.0, 150.0));
    let out = ed.output_image();
    assert_eq!(out.pixel(200, 150), Some(Rgba::rgb(0xFF, 0x3B, 0x30)));
    assert_eq!(out.pixel(200, 20), Some(Rgba::WHITE));
}

#[test]
fn each_tool_remembers_its_own_colour() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Highlight);
    drag(&mut ed, o, (20.0, 100.0), (200.0, 100.0));
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (20.0, 200.0), (200.0, 250.0));
    assert_eq!(ed.doc.items[0].style.color, Rgba::rgb(0xFF, 0xCC, 0x00), "highlighter defaults to yellow");
    assert_eq!(ed.doc.items[1].style.color, Rgba::rgb(0xFF, 0x3B, 0x30), "arrow keeps red");
}

#[test]
fn wheel_zooms_about_the_cursor() {
    let Some((mut ed, o)) = editor() else { return };
    let (x, y) = (o.x + 100.0, o.y + 100.0);
    ed.handle(Event::Wheel { delta: 1.0, x, y }, Mods::NONE);
    assert_eq!(ed.zoom(), 1.5);
    // The image point under the cursor must not have moved: draw there and check where it lands.
    ed.set_tool(Tool::Counter);
    ed.handle(Event::MouseDown { button: Button::Left, x, y }, Mods::NONE);
    ed.handle(Event::MouseUp { button: Button::Left, x, y }, Mods::NONE);
    match ed.doc.items[0].shape {
        Shape::Counter { c, .. } => assert!(c.dist(Pt::new(100.0, 100.0)) < 1.0, "landed at {c:?}"),
        _ => panic!("expected a counter"),
    }
    ed.handle(Event::KeyDown(Key::Char('0')), Mods::CTRL);
    assert_eq!(ed.zoom(), 1.0);
}

#[test]
fn ruler_scan_stops_at_colour_edges() {
    let mut img = Image::filled(100, 40, Rgba::WHITE);
    // A 30 px wide dark block from x = 40 to 69.
    for y in 10..30 {
        for x in 40..70 {
            let i = (y * 100 + x) * 4;
            img.data[i..i + 4].copy_from_slice(&[20, 20, 20, 255]);
        }
    }
    let (a, b) = scan_extent(&img, img.rect(), 55, 20, true).unwrap();
    assert_eq!((a.x, b.x), (40.0, 70.0));
    let (a, b) = scan_extent(&img, img.rect(), 55, 20, false).unwrap();
    assert_eq!((a.y, b.y), (10.0, 30.0));
    // From the white margin the run extends to the block on one side and the image edge on the other.
    let (a, b) = scan_extent(&img, img.rect(), 5, 20, true).unwrap();
    assert_eq!((a.x, b.x), (0.0, 40.0));
}

/// A picture shaped like a scrolling capture: 400 wide, 6000 tall, with a marker row every 100.
fn tall_editor() -> Option<Editor> {
    let fonts = Rc::new(Fonts::load_system()?);
    let mut img = Image::filled(400, 6000, Rgba::WHITE);
    for y in (0..6000usize).step_by(100) {
        for x in 0..400usize {
            let i = (y * 400 + x) * 4;
            img.data[i..i + 4].copy_from_slice(&[0, 0, (y / 100) as u8, 255]);
        }
    }
    let mut ed = Editor::new(img, fonts, 1.0);
    ed.resize(W, H, 1.0);
    Some(ed)
}

#[test]
fn a_long_capture_opens_readable_at_the_top_instead_of_as_a_sliver() {
    let Some(mut ed) = tall_editor() else { return };
    assert!(ed.is_document_view());
    assert_eq!(ed.zoom(), 1.0, "fitted to its width, not squeezed to fit its height");
    // The very first row of the picture is on screen: draw on it and check where it landed.
    ed.set_tool(Tool::Counter);
    let (x, y) = (W as f32 / 2.0, 46.0 + 20.0 + 5.0);
    ed.handle(Event::MouseDown { button: Button::Left, x, y }, Mods::NONE);
    ed.handle(Event::MouseUp { button: Button::Left, x, y }, Mods::NONE);
    match ed.doc.items[0].shape {
        Shape::Counter { c, .. } => assert!(c.y < 12.0, "expected near the top of the picture, got {c:?}"),
        _ => panic!("expected a counter"),
    }
}

#[test]
fn the_wheel_and_paging_keys_scroll_a_long_capture_and_stop_at_its_ends() {
    let Some(mut ed) = tall_editor() else { return };
    let centre = (W as f32 / 2.0, H as f32 / 2.0);
    let row_at_centre = |ed: &mut Editor| -> f32 {
        ed.set_tool(Tool::Counter);
        ed.handle(Event::MouseDown { button: Button::Left, x: centre.0, y: centre.1 }, Mods::NONE);
        ed.handle(Event::MouseUp { button: Button::Left, x: centre.0, y: centre.1 }, Mods::NONE);
        let y = match ed.doc.items.last().unwrap().shape {
            Shape::Counter { c, .. } => c.y,
            _ => panic!("expected a counter"),
        };
        ed.undo();
        y
    };
    let start = row_at_centre(&mut ed);

    ed.handle(Event::Wheel { delta: -3.0, x: centre.0, y: centre.1 }, Mods::NONE);
    assert_eq!(ed.zoom(), 1.0, "the wheel scrolls here rather than zooming");
    let after_wheel = row_at_centre(&mut ed);
    assert!((after_wheel - start - 240.0).abs() < 1.0, "three notches down should move 240 px, moved {}", after_wheel - start);

    key(&mut ed, Key::PageDown, Mods::NONE);
    assert!(row_at_centre(&mut ed) > after_wheel + 300.0);

    key(&mut ed, Key::End, Mods::NONE);
    let at_end = row_at_centre(&mut ed);
    assert!(at_end > 5600.0 && at_end < 6000.0, "End shows the bottom, centre row {at_end}");
    key(&mut ed, Key::PageDown, Mods::NONE);
    assert_eq!(row_at_centre(&mut ed), at_end, "there is nothing past the end");

    key(&mut ed, Key::Home, Mods::NONE);
    assert_eq!(row_at_centre(&mut ed), start);

    // Ctrl+wheel still zooms.
    ed.handle(Event::Wheel { delta: 1.0, x: centre.0, y: centre.1 }, Mods::CTRL);
    assert_eq!(ed.zoom(), 1.5);
}

#[test]
fn an_ordinary_capture_still_zooms_with_the_wheel() {
    let Some((mut ed, o)) = editor() else { return };
    assert!(!ed.is_document_view());
    ed.handle(Event::Wheel { delta: 1.0, x: o.x + 100.0, y: o.y + 100.0 }, Mods::NONE);
    assert_eq!(ed.zoom(), 1.5);
}

// ---- opening pictures -------------------------------------------------------------------------

#[test]
fn an_untouched_picture_makes_way_for_the_next_one_straight_away() {
    let Some((mut ed, _)) = editor() else { return };
    ed.request_replace();
    assert!(matches!(ed.take_actions().as_slice(), [Action::Proceed]));
    assert!(!ed.is_prompt_open());
}

#[test]
fn opening_another_picture_over_unsaved_edits_asks_first() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_name("shot");
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_replace();
    assert!(ed.take_actions().is_empty(), "nothing is replaced until the question is answered");
    assert!(ed.is_prompt_open());
    // Enter saves, then lets the new picture in.
    key(&mut ed, Key::Enter, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }, Action::Proceed] if name == "shot"));
}

#[test]
fn cancelling_the_question_keeps_the_current_picture() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_replace();
    // Esc here means "not now": unlike when closing, it must not throw the edits away.
    key(&mut ed, Key::Escape, Mods::NONE);
    assert!(ed.take_actions().is_empty());
    assert!(!ed.is_prompt_open());
    assert_eq!(ed.doc.items.len(), 1);
}

#[test]
fn never_ask_lets_the_new_picture_in_without_saving() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_replace();
    assert!(ed.is_prompt_open());
    ed.on_close = OnClose::Discard;
    // Asking again with "never ask" in force answers on the user's behalf.
    ed.request_replace();
    assert!(matches!(ed.take_actions().as_slice(), [Action::Proceed]));
}

#[test]
fn the_close_setting_decides_what_happens_to_edits_when_another_picture_opens() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_name("shot");
    ed.on_close = OnClose::Save;
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_replace();
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }, Action::Proceed] if name == "shot"));
}

#[test]
fn an_opened_file_is_saved_as_a_separate_edited_copy() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_opened_file("holiday");
    ed.set_extension("JPG");
    assert_eq!(ed.extension(), "jpg");
    assert_eq!(ed.title(), "holiday", "the title names the file that was opened");
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    key(&mut ed, Key::Char('S'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }] if name == "holiday edited"));
    assert_eq!(ed.title(), "holiday edited");
    // Later saves keep going to the same copy.
    drag(&mut ed, o, (200.0, 50.0), (300.0, 90.0));
    key(&mut ed, Key::Char('S'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }] if name == "holiday edited"));
}

#[test]
fn the_name_question_for_an_opened_file_suggests_the_edited_copy() {
    let Some((mut ed, o)) = editor() else { return };
    ed.set_opened_file("holiday");
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_close();
    key(&mut ed, Key::Enter, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }, Action::Close] if name == "holiday edited"));

    // A name typed into the question wins over the suggestion.
    let Some((mut ed, o)) = editor() else { return };
    ed.set_opened_file("holiday");
    ed.set_tool(Tool::Arrow);
    drag(&mut ed, o, (50.0, 50.0), (150.0, 90.0));
    ed.request_close();
    for c in "beach".chars() {
        ed.handle(Event::Text(c), Mods::NONE);
    }
    key(&mut ed, Key::Enter, Mods::NONE);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }, Action::Close] if name == "beach"));
}

#[test]
fn a_new_capture_resets_the_file_type_and_naming() {
    let Some((mut ed, _)) = editor() else { return };
    ed.set_opened_file("holiday");
    ed.set_extension("jpg");
    ed.set_image(Image::filled(10, 10, Rgba::WHITE));
    assert_eq!(ed.extension(), "png");
    ed.set_name("Cropmark 2026-12-06 10.00.00");
    ed.set_tool(Tool::Rect);
    key(&mut ed, Key::Char('S'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::Save { name, .. }] if name == "Cropmark 2026-12-06 10.00.00"));
}

#[test]
fn ctrl_o_and_ctrl_shift_v_ask_the_shell_to_open_something() {
    let Some((mut ed, _)) = editor() else { return };
    key(&mut ed, Key::Char('O'), Mods::CTRL);
    assert!(matches!(ed.take_actions().as_slice(), [Action::OpenFile]));
    key(&mut ed, Key::Char('V'), Mods::CTRL_SHIFT);
    assert!(matches!(ed.take_actions().as_slice(), [Action::OpenClipboard]));
    // Plain Ctrl+V is kept free for pasting a picture onto this one, later.
    key(&mut ed, Key::Char('V'), Mods::CTRL);
    assert!(ed.take_actions().is_empty());
}
