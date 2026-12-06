//! The annotation editor: a self-contained UI that takes input events and paints itself into a
//! BGRA buffer. It knows nothing about the operating system; the shell forwards input, blits the
//! buffer, and carries out the [`Action`]s the editor asks for (clipboard, files, pinning).

use crate::color::Rgba;
use crate::doc::{self, Doc, Item, Shape, Style};
use crate::draw::{label_size, Canvas};
use crate::font::Fonts;
use crate::geom::{Pt, RectF, RectI};
use crate::icons::{draw_icon, Icon};
use crate::image::{blit_scaled, Image};
use crate::input::{Button, Cursor, Event, Key, Mods};
use crate::settings::{AfterCopy, OnClose};
use crate::textfield::{sanitize_file_name, TextField};
use crate::theme::{ACCENT, ACCENT_HOT, BAR, BAR_EDGE, BG, DISABLED, FG, FG_DIM, HOVER};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const PALETTE: [Rgba; 8] = [
    Rgba::rgb(0xFF, 0x3B, 0x30),
    Rgba::rgb(0xFF, 0x95, 0x00),
    Rgba::rgb(0xFF, 0xCC, 0x00),
    Rgba::rgb(0x34, 0xC7, 0x59),
    Rgba::rgb(0x0A, 0x84, 0xFF),
    Rgba::rgb(0xAF, 0x52, 0xDE),
    Rgba::rgb(0x1C, 0x1C, 0x1E),
    Rgba::rgb(0xFF, 0xFF, 0xFF),
];

/// Stroke widths in logical pixels; multiplied by the display scale.
const WIDTHS: [f32; 3] = [2.0, 4.0, 7.0];

const ZOOMS: [f32; 22] = [
    0.05, 0.1, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0,
    32.0, 48.0, 64.0,
];

const RULER: Rgba = Rgba::rgb(0xFF, 0x5A, 0x1F);

/// Largest per-channel difference the ruler treats as "the same colour" while scanning.
const RULER_TOLERANCE: i32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Arrow,
    Line,
    Rect,
    Oval,
    Pen,
    Highlight,
    Text,
    Counter,
    Blur,
    Pixelate,
    Spotlight,
    Measure,
}

impl Tool {
    pub const ALL: [Tool; 13] = [
        Tool::Select,
        Tool::Arrow,
        Tool::Line,
        Tool::Rect,
        Tool::Oval,
        Tool::Pen,
        Tool::Highlight,
        Tool::Text,
        Tool::Counter,
        Tool::Blur,
        Tool::Pixelate,
        Tool::Spotlight,
        Tool::Measure,
    ];

    pub fn icon(self) -> Icon {
        match self {
            Tool::Select => Icon::Select,
            Tool::Arrow => Icon::Arrow,
            Tool::Line => Icon::Line,
            Tool::Rect => Icon::Rect,
            Tool::Oval => Icon::Oval,
            Tool::Pen => Icon::Pen,
            Tool::Highlight => Icon::Highlight,
            Tool::Text => Icon::Text,
            Tool::Counter => Icon::Counter,
            Tool::Blur => Icon::Blur,
            Tool::Pixelate => Icon::Pixelate,
            Tool::Spotlight => Icon::Spotlight,
            Tool::Measure => Icon::Measure,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select / crop",
            Tool::Arrow => "Arrow",
            Tool::Line => "Line",
            Tool::Rect => "Rectangle",
            Tool::Oval => "Oval",
            Tool::Pen => "Freehand",
            Tool::Highlight => "Highlighter",
            Tool::Text => "Text",
            Tool::Counter => "Step counter",
            Tool::Blur => "Blur",
            Tool::Pixelate => "Pixelate",
            Tool::Spotlight => "Spotlight",
            Tool::Measure => "Measure",
        }
    }

    pub fn key(self) -> char {
        match self {
            Tool::Select => 'V',
            Tool::Arrow => 'A',
            Tool::Line => 'L',
            Tool::Rect => 'R',
            Tool::Oval => 'O',
            Tool::Pen => 'F',
            Tool::Highlight => 'H',
            Tool::Text => 'T',
            Tool::Counter => 'N',
            Tool::Blur => 'B',
            Tool::Pixelate => 'X',
            Tool::Spotlight => 'S',
            Tool::Measure => 'M',
        }
    }

    pub fn from_key(c: char) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.key() == c)
    }

    /// Tools whose shape is a pixel-aligned box.
    fn is_box(self) -> bool {
        matches!(self, Tool::Rect | Tool::Oval | Tool::Blur | Tool::Pixelate | Tool::Spotlight)
    }
}

/// Things the editor needs the shell to do on its behalf.
pub enum Action {
    Copy(Image),
    CopyText(String),
    /// Write the picture into the screenshots folder(s) as `name`.png.
    Save { img: Image, name: String },
    /// Ask where to save; `name` is the suggested file name.
    SaveAs { img: Image, name: String },
    /// Recognise the text in this image and copy it to the clipboard.
    Ocr(Image),
    /// Float this image on screen. The offset is where it sat within the original capture.
    Pin(Image, (i32, i32)),
    Close,
    /// Send the editor window to the taskbar.
    Minimise,
    /// The picture waiting to replace this one may now be loaded: any unsaved edits have been
    /// saved or deliberately dropped. Answers [`Editor::request_replace`].
    Proceed,
    /// Ask for a file to open.
    OpenFile,
    /// Open whatever image (or image file) is on the clipboard.
    OpenClipboard,
    /// Call [`Editor::tick`] after roughly this many milliseconds.
    Timer(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BtnId {
    Tool(Tool),
    Color(usize),
    Width(usize),
    Undo,
    Redo,
    Ocr,
    Pin,
    Copy,
    Save,
}

/// Which question the name panel is asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptKind {
    /// "Save" was clicked: pick a name, save, carry on editing.
    SaveAs,
    /// The editor is closing with unsaved edits.
    CloseAsk,
    /// Another picture is about to replace this one, which has unsaved edits.
    ReplaceAsk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptBtn {
    Save,
    Discard,
    /// Cancel, or "Keep editing" when closing.
    Back,
}

struct Prompt {
    kind: PromptKind,
    field: TextField,
    hover: Option<PromptBtn>,
    pressed: Option<PromptBtn>,
}

struct PromptLayout {
    panel: RectF,
    field: RectF,
    buttons: Vec<(PromptBtn, RectF, &'static str)>,
}

#[derive(Clone, Copy)]
struct Btn {
    id: BtnId,
    r: RectF,
}

#[derive(Clone)]
enum Drag {
    None,
    Pan { mouse0: Pt, pan0: Pt },
    Create { origin: Pt },
    Move { last: Pt },
    Handle { idx: usize, start: Shape },
    Marquee { origin: Pt },
    Button(BtnId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    H,
    V,
}

type Snapshot = (Vec<Item>, Option<RectI>);

pub struct Editor {
    fonts: Rc<Fonts>,
    pub doc: Doc,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// State captured when a change began; pushed to `undo` once the change turns out to be real.
    pending: Option<Snapshot>,
    flat: Image,
    flat_dirty: bool,

    w: i32,
    h: i32,
    scale: f32,
    zoom: f32,
    pan: Pt,
    /// True until the user zooms or pans, so the image keeps fitting as the window resizes.
    fitted: bool,
    /// The picture is far taller than the window (a scrolling capture), so it is shown like a
    /// document: fitted to the width, starting at the top, and the wheel scrolls it.
    tall: bool,

    tool: Tool,
    color_idx: usize,
    width_idx: usize,
    /// Colour and width last used with each tool, indexed like [`Tool::ALL`].
    tool_styles: [(usize, usize); 13],
    sel: Option<usize>,
    marquee: Option<RectF>,
    drag: Drag,
    drag_button: Button,
    mouse: Pt,
    mouse_inside: bool,
    space: bool,
    edit: Option<usize>,
    caret: usize,
    ruler_axis: Option<Axis>,
    ruler: Option<(Pt, Pt)>,
    toast: Option<(String, Instant)>,

    buttons: Vec<Btn>,
    hover: Option<BtnId>,
    actions: Vec<Action>,

    /// File name of this picture, without extension.
    name: String,
    /// Extension a save will use, without the dot.
    ext: String,
    /// Name to suggest the first time an opened file is saved, so the original is not
    /// mistaken for the copy. Cleared once a name has been chosen.
    first_save_name: Option<String>,
    /// Where a save goes, shown in the name panel (e.g. "Pictures\\Screenshots").
    save_hint: String,
    /// Document state at the last save; `None` if it has never been written to disk.
    saved_state: Option<Snapshot>,
    prompt: Option<Prompt>,

    pub wheel_zooms: bool,
    pub esc_copies: bool,
    pub on_close: OnClose,
    pub after_copy: AfterCopy,
}

impl Editor {
    pub fn new(img: Image, fonts: Rc<Fonts>, scale: f32) -> Self {
        let flat = img.clone();
        let mut e = Editor {
            fonts,
            doc: Doc::new(img),
            undo: Vec::new(),
            redo: Vec::new(),
            pending: None,
            flat,
            flat_dirty: false,
            w: 0,
            h: 0,
            scale,
            zoom: 1.0,
            pan: Pt::default(),
            fitted: true,
            tall: false,
            tool: Tool::Arrow,
            color_idx: 0,
            width_idx: 1,
            tool_styles: {
                let mut t = [(0, 1); 13];
                t[Tool::Highlight as usize] = (2, 1);
                t
            },
            sel: None,
            marquee: None,
            drag: Drag::None,
            drag_button: Button::Left,
            mouse: Pt::new(-1.0, -1.0),
            mouse_inside: false,
            space: false,
            edit: None,
            caret: 0,
            ruler_axis: None,
            ruler: None,
            toast: None,
            buttons: Vec::new(),
            hover: None,
            actions: Vec::new(),
            name: "Screenshot".to_string(),
            ext: "png".to_string(),
            first_save_name: None,
            save_hint: String::new(),
            saved_state: None,
            prompt: None,
            wheel_zooms: true,
            esc_copies: true,
            on_close: OnClose::Ask,
            after_copy: AfterCopy::Close,
        };
        e.layout();
        e
    }

    /// Replace the document with a fresh capture, keeping tool and style choices.
    pub fn set_image(&mut self, img: Image) {
        self.flat = img.clone();
        self.doc = Doc::new(img);
        self.undo.clear();
        self.redo.clear();
        self.pending = None;
        self.flat_dirty = false;
        self.sel = None;
        self.marquee = None;
        self.edit = None;
        self.drag = Drag::None;
        self.ruler_axis = None;
        self.ruler = None;
        self.saved_state = None;
        self.prompt = None;
        self.first_save_name = None;
        self.ext = "png".to_string();
        self.fitted = true;
        self.fit();
    }

    /// Smallest client size at which the toolbar still fits.
    pub fn min_size(scale: f32) -> (i32, i32) {
        ((740.0 * scale).round() as i32, (320.0 * scale).round() as i32)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
    }

    /// This picture was opened from a file called `stem`. The title shows that name, and the
    /// first save suggests "`stem` edited" so the copy is easy to tell from the original.
    pub fn set_opened_file(&mut self, stem: &str) {
        self.name = stem.to_string();
        self.first_save_name = Some(format!("{stem} edited"));
    }

    pub fn extension(&self) -> &str {
        &self.ext
    }

    /// The file type a save produces, e.g. "jpg" to keep an opened photo a JPEG.
    pub fn set_extension(&mut self, ext: &str) {
        self.ext = ext.trim_start_matches('.').to_ascii_lowercase();
    }

    /// Name the next save would use.
    fn save_name(&self) -> String {
        self.first_save_name.clone().unwrap_or_else(|| self.name.clone())
    }

    /// Describe where saves go, for the name panel.
    pub fn set_save_hint(&mut self, hint: impl Into<String>) {
        self.save_hint = hint.into();
    }

    /// Record that the document as it stands now is on disk.
    pub fn mark_saved(&mut self) {
        self.saved_state = Some(self.snapshot());
    }

    /// A save that was assumed to succeed did not.
    pub fn mark_unsaved(&mut self) {
        self.saved_state = None;
    }

    /// True once the picture differs from the original capture.
    pub fn is_edited(&self) -> bool {
        !self.doc.items.is_empty() || self.doc.crop.is_some()
    }

    pub fn has_unsaved_changes(&self) -> bool {
        match &self.saved_state {
            Some(s) => s.0 != self.doc.items || s.1 != self.doc.crop,
            None => self.is_edited(),
        }
    }

    /// Window title: the picture's name, marked while it has unsaved edits.
    pub fn title(&self) -> String {
        if self.has_unsaved_changes() {
            format!("{} •", self.name)
        } else {
            self.name.clone()
        }
    }

    pub fn is_prompt_open(&self) -> bool {
        self.prompt.is_some()
    }

    /// Client size that shows an image of the given size at 100% with a comfortable margin.
    pub fn preferred_size(img_w: u32, img_h: u32, scale: f32) -> (i32, i32) {
        let (min_w, min_h) = Self::min_size(scale);
        let margin = (2.0 * 28.0 * scale).round() as i32;
        let bars = ((46.0 + 34.0) * scale).round() as i32;
        ((img_w as i32 + margin).max(min_w), (img_h as i32 + margin + bars).max(min_h))
    }

    pub fn resize(&mut self, w: i32, h: i32, scale: f32) {
        if (w, h) == (self.w, self.h) && scale == self.scale {
            return;
        }
        self.w = w.max(1);
        self.h = h.max(1);
        self.scale = scale;
        self.layout();
        if self.fitted {
            self.fit();
        } else {
            self.clamp_pan();
        }
    }

    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn selection(&self) -> Option<usize> {
        self.sel
    }

    pub fn marquee(&self) -> Option<RectF> {
        self.marquee
    }

    pub fn is_editing_text(&self) -> bool {
        self.edit.is_some()
    }

    /// Show a short message over the canvas.
    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_millis(1600)));
        self.actions.push(Action::Timer(1700));
    }

    /// Expire timed UI. Returns true if a repaint is needed.
    pub fn tick(&mut self) -> bool {
        match &self.toast {
            Some((_, until)) if Instant::now() >= *until => {
                self.toast = None;
                true
            }
            _ => false,
        }
    }

    // ---- geometry -------------------------------------------------------------------------

    fn toolbar_h(&self) -> i32 {
        (46.0 * self.scale).round() as i32
    }

    fn bottom_h(&self) -> i32 {
        (34.0 * self.scale).round() as i32
    }

    fn canvas_rect(&self) -> RectI {
        let top = self.toolbar_h();
        RectI::new(0, top, self.w, (self.h - top - self.bottom_h()).max(0))
    }

    fn to_view(&self, p: Pt) -> Pt {
        Pt::new(self.pan.x + p.x * self.zoom, self.pan.y + p.y * self.zoom)
    }

    fn to_img(&self, p: Pt) -> Pt {
        Pt::new((p.x - self.pan.x) / self.zoom, (p.y - self.pan.y) / self.zoom)
    }

    fn view_rect(&self, r: RectF) -> RectF {
        RectF::new(self.pan.x + r.x * self.zoom, self.pan.y + r.y * self.zoom, r.w * self.zoom, r.h * self.zoom)
    }

    /// Snap an image-space point to the nearest pixel corner.
    fn snap(&self, p: Pt) -> Pt {
        Pt::new(p.x.round(), p.y.round())
    }

    /// Hit slop in image pixels: a few screen pixels regardless of zoom.
    fn tol(&self) -> f32 {
        5.0 * self.scale / self.zoom
    }

    fn style(&self) -> Style {
        Style { color: PALETTE[self.color_idx], width: (WIDTHS[self.width_idx] * self.scale).round() }
    }

    fn fit(&mut self) {
        let area = self.canvas_rect();
        let crop = self.doc.crop_rect();
        if area.is_empty() || crop.is_empty() {
            return;
        }
        let margin = 2.0 * (20.0 * self.scale).round();
        let zx = (area.w as f32 - margin) / crop.w as f32;
        let zy = (area.h as f32 - margin) / crop.h as f32;
        // Shrinking a long scrolling capture until it all fits leaves an unreadable sliver.
        let width_fit = zx.min(1.0);
        self.tall = zy < width_fit * 0.4;
        if self.tall {
            self.zoom = width_fit.clamp(0.02, 1.0);
            self.center();
            self.pan.y = (area.y as f32 + margin * 0.5 - crop.y as f32 * self.zoom).round();
        } else {
            self.zoom = zx.min(zy).clamp(0.02, 1.0);
            self.center();
        }
    }

    pub fn is_document_view(&self) -> bool {
        self.tall
    }

    /// Move the view vertically by `dy` screen pixels (positive moves the picture down).
    fn scroll_view(&mut self, dy: f32) {
        self.pan.y = (self.pan.y + dy).round();
        self.fitted = false;
        self.clamp_view_to_document();
    }

    /// In document view, stop at the top and bottom of the picture instead of scrolling it away.
    fn clamp_view_to_document(&mut self) {
        let area = self.canvas_rect().to_f();
        let v = self.view_rect(self.doc.crop_rect().to_f());
        let margin = (20.0 * self.scale).round();
        if self.tall && v.h + 2.0 * margin > area.h {
            let top = area.y + margin - (v.y - self.pan.y);
            let bottom = area.bottom() - margin - v.h - (v.y - self.pan.y);
            self.pan.y = self.pan.y.clamp(bottom.min(top), top);
        } else {
            self.clamp_pan();
        }
    }

    fn center(&mut self) {
        let area = self.canvas_rect();
        let crop = self.doc.crop_rect();
        let cx = crop.x as f32 + crop.w as f32 * 0.5;
        let cy = crop.y as f32 + crop.h as f32 * 0.5;
        self.pan = Pt::new(
            (area.x as f32 + area.w as f32 * 0.5 - cx * self.zoom).round(),
            (area.y as f32 + area.h as f32 * 0.5 - cy * self.zoom).round(),
        );
    }

    fn zoom_at(&mut self, anchor: Pt, zoom: f32) {
        let ip = self.to_img(anchor);
        self.zoom = zoom.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]);
        self.pan = Pt::new((anchor.x - ip.x * self.zoom).round(), (anchor.y - ip.y * self.zoom).round());
        self.fitted = false;
        self.clamp_pan();
    }

    fn zoom_step(&mut self, anchor: Pt, up: bool) {
        let z = if up {
            ZOOMS.iter().copied().find(|&z| z > self.zoom * 1.01).unwrap_or(ZOOMS[ZOOMS.len() - 1])
        } else {
            ZOOMS.iter().rev().copied().find(|&z| z < self.zoom * 0.99).unwrap_or(ZOOMS[0])
        };
        self.zoom_at(anchor, z);
    }

    /// Keep at least a sliver of the image inside the canvas so it can't be lost off-screen.
    fn clamp_pan(&mut self) {
        let area = self.canvas_rect().to_f();
        let v = self.view_rect(self.doc.crop_rect().to_f());
        let keep = (48.0 * self.scale).min(v.w).min(v.h);
        let min_x = area.x + keep - v.w;
        let max_x = area.right() - keep;
        let min_y = area.y + keep - v.h;
        let max_y = area.bottom() - keep;
        let nx = v.x.clamp(min_x.min(max_x), max_x.max(min_x));
        let ny = v.y.clamp(min_y.min(max_y), max_y.max(min_y));
        self.pan = Pt::new(self.pan.x + (nx - v.x), self.pan.y + (ny - v.y));
    }

    fn layout(&mut self) {
        let s = self.scale;
        self.buttons.clear();
        let th = self.toolbar_h() as f32;
        let size = (34.0 * s).round();
        let gap = (2.0 * s).round();
        let y = ((th - size) * 0.5).round();
        let mut x = (8.0 * s).round();
        for t in Tool::ALL {
            self.buttons.push(Btn { id: BtnId::Tool(t), r: RectF::new(x, y, size, size) });
            x += size + gap;
        }
        let mut rx = self.w as f32 - (8.0 * s).round() - size;
        for id in [BtnId::Save, BtnId::Copy, BtnId::Pin, BtnId::Ocr] {
            self.buttons.push(Btn { id, r: RectF::new(rx, y, size, size) });
            rx -= size + gap;
        }
        rx -= (10.0 * s).round();
        for id in [BtnId::Redo, BtnId::Undo] {
            self.buttons.push(Btn { id, r: RectF::new(rx, y, size, size) });
            rx -= size + gap;
        }

        let bh = self.bottom_h() as f32;
        let by = self.h as f32 - bh;
        let sw = (20.0 * s).round();
        let cy = by + ((bh - sw) * 0.5).round();
        let mut x = (12.0 * s).round();
        for i in 0..PALETTE.len() {
            self.buttons.push(Btn { id: BtnId::Color(i), r: RectF::new(x, cy, sw, sw) });
            x += sw + (6.0 * s).round();
        }
        x += (10.0 * s).round();
        let ww = (26.0 * s).round();
        for i in 0..WIDTHS.len() {
            self.buttons.push(Btn { id: BtnId::Width(i), r: RectF::new(x, cy - (2.0 * s).round(), ww, sw + (4.0 * s).round()) });
            x += ww + gap;
        }
    }

    fn btn_at(&self, p: Pt) -> Option<BtnId> {
        self.buttons.iter().find(|b| b.r.inflate(1.0).contains(p)).map(|b| b.id)
    }

    fn item_at(&self, ip: Pt, tol: f32) -> Option<usize> {
        // Vector items sit above raster effects, so test them first, topmost first.
        let hit = |raster: bool| {
            self.doc
                .items
                .iter()
                .enumerate()
                .rev()
                .find(|(_, it)| it.is_raster_effect() == raster && it.hit(ip, tol, &self.fonts))
                .map(|(i, _)| i)
        };
        hit(false).or_else(|| hit(true))
    }

    fn handle_at(&self, item: usize, view: Pt) -> Option<usize> {
        let reach = 7.0 * self.scale;
        self.doc.items.get(item)?.handles().iter().position(|h| self.to_view(*h).dist(view) <= reach)
    }

    // ---- undo -----------------------------------------------------------------------------

    fn snapshot(&self) -> Snapshot {
        (self.doc.items.clone(), self.doc.crop)
    }

    fn begin_change(&mut self) {
        if self.pending.is_none() {
            self.pending = Some(self.snapshot());
        }
    }

    fn end_change(&mut self) {
        if let Some(before) = self.pending.take() {
            if before.0 != self.doc.items || before.1 != self.doc.crop {
                self.undo.push(before);
                if self.undo.len() > 200 {
                    self.undo.remove(0);
                }
                self.redo.clear();
            }
        }
    }

    fn restore(&mut self, s: Snapshot) {
        let crop_changed = s.1 != self.doc.crop;
        self.doc.items = s.0;
        self.doc.crop = s.1;
        self.sel = None;
        self.edit = None;
        self.flat_dirty = true;
        if crop_changed {
            self.marquee = None;
            self.fitted = true;
            self.fit();
        }
    }

    pub fn undo(&mut self) {
        self.commit_text();
        if let Some(s) = self.undo.pop() {
            self.redo.push(self.snapshot());
            self.restore(s);
        }
    }

    pub fn redo(&mut self) {
        self.commit_text();
        if let Some(s) = self.redo.pop() {
            self.undo.push(self.snapshot());
            self.restore(s);
        }
    }

    // ---- commands -------------------------------------------------------------------------

    pub fn set_tool(&mut self, t: Tool) {
        self.commit_text();
        self.tool = t;
        (self.color_idx, self.width_idx) = self.tool_styles[t as usize];
        self.sel = None;
        self.ruler_axis = None;
        self.ruler = None;
    }

    fn set_color(&mut self, i: usize) {
        self.color_idx = i;
        self.tool_styles[self.tool as usize].0 = i;
        if let Some(s) = self.sel {
            self.begin_change();
            self.doc.items[s].style.color = PALETTE[i];
            self.flat_dirty = true;
            if self.edit.is_none() {
                self.end_change();
            }
        }
    }

    fn set_width(&mut self, i: usize) {
        self.width_idx = i;
        self.tool_styles[self.tool as usize].1 = i;
        if let Some(s) = self.sel {
            self.begin_change();
            self.doc.items[s].style.width = (WIDTHS[i] * self.scale).round();
            self.flat_dirty = true;
            if self.edit.is_none() {
                self.end_change();
            }
        }
    }

    fn ensure_flat(&mut self) {
        if self.flat_dirty {
            self.flat = self.doc.flatten(&self.fonts);
            self.flat_dirty = false;
        }
    }

    /// The part of the capture that a copy, save or pin covers: the marquee if there is one,
    /// otherwise the whole (cropped) document. In base-image pixels.
    pub fn output_rect(&self) -> RectI {
        let crop = self.doc.crop_rect();
        match self.marquee.map(|m| m.round().intersect(&crop)) {
            Some(r) if !r.is_empty() => r,
            _ => crop,
        }
    }

    /// The image a copy or save should produce.
    pub fn output_image(&mut self) -> Image {
        self.commit_text();
        self.ensure_flat();
        let r = self.output_rect();
        if r == self.flat.rect() {
            self.flat.clone()
        } else {
            self.flat.crop(r)
        }
    }

    fn copy(&mut self) {
        let img = self.output_image();
        self.actions.push(Action::Copy(img));
    }

    /// Ctrl+C and the Copy button: copy, then get out of the way if the user has asked for
    /// that. Closing goes through the normal close path, so unsaved edits still get their say.
    fn copy_and_finish(&mut self) {
        self.copy();
        match self.after_copy {
            AfterCopy::Stay => {}
            AfterCopy::Minimise => self.actions.push(Action::Minimise),
            AfterCopy::Close => self.request_close(),
        }
    }

    /// The whole (cropped) picture, ignoring any marquee: what a save writes.
    fn document_image(&mut self) -> Image {
        self.commit_text();
        self.ensure_flat();
        let crop = self.doc.crop_rect();
        if crop == self.flat.rect() {
            self.flat.clone()
        } else {
            self.flat.crop(crop)
        }
    }

    /// Save under the current name without asking anything.
    fn save_now(&mut self) {
        let img = self.document_image();
        self.name = self.save_name();
        self.first_save_name = None;
        self.actions.push(Action::Save { img, name: self.name.clone() });
        self.mark_saved();
    }

    fn open_prompt(&mut self, kind: PromptKind) {
        self.commit_text();
        self.drag = Drag::None;
        self.hover = None;
        let suggestion = self.save_name();
        self.prompt = Some(Prompt { kind, field: TextField::new(&suggestion), hover: None, pressed: None });
    }

    /// Another picture wants to take this one's place. Unsaved edits are handled the way the
    /// user has chosen for closing; once that is settled the editor answers with
    /// [`Action::Proceed`]. If the user decides to keep editing, nothing is emitted.
    pub fn request_replace(&mut self) {
        self.prompt = None;
        self.commit_text();
        if self.has_unsaved_changes() {
            match self.on_close {
                OnClose::Ask => {
                    self.open_prompt(PromptKind::ReplaceAsk);
                    return;
                }
                OnClose::Save => self.save_now(),
                OnClose::Discard => {}
            }
        }
        self.actions.push(Action::Proceed);
    }

    /// Close the editor, first dealing with unsaved edits the way the user has chosen.
    /// Called for Esc, Ctrl+W and the window's close button.
    pub fn request_close(&mut self) {
        if let Some(p) = &self.prompt {
            // Asked to close a second time while being asked about saving: take that as "no".
            if p.kind == PromptKind::CloseAsk {
                self.prompt = None;
                self.actions.push(Action::Close);
                return;
            }
            self.prompt = None;
        }
        self.commit_text();
        if self.has_unsaved_changes() {
            match self.on_close {
                OnClose::Ask => {
                    self.open_prompt(PromptKind::CloseAsk);
                    return;
                }
                OnClose::Save => self.save_now(),
                OnClose::Discard => {}
            }
        }
        self.actions.push(Action::Close);
    }

    fn prompt_choose(&mut self, choice: PromptBtn) {
        let Some(p) = self.prompt.take() else { return };
        let then = match p.kind {
            PromptKind::CloseAsk => Some(Action::Close),
            PromptKind::ReplaceAsk => Some(Action::Proceed),
            PromptKind::SaveAs => None,
        };
        match choice {
            PromptBtn::Back => {}
            PromptBtn::Discard => self.actions.extend(then),
            PromptBtn::Save => {
                let typed = sanitize_file_name(p.field.text());
                if !typed.is_empty() {
                    self.first_save_name = Some(typed);
                }
                self.save_now();
                self.actions.extend(then);
            }
        }
    }

    fn prompt_layout(&self) -> Option<PromptLayout> {
        let p = self.prompt.as_ref()?;
        let s = self.scale;
        let area = self.canvas_rect().to_f();
        let w = (440.0 * s).min(area.w - 24.0 * s).max(200.0 * s);
        let h = 164.0 * s;
        let panel = RectF::new((area.x + (area.w - w) * 0.5).round(), (area.y + (area.h - h) * 0.4).max(area.y + 4.0).round(), w, h);
        let pad = 18.0 * s;
        let ext_w = self.fonts.measure(&format!(".{}", self.ext), 13.0 * s, false) + 8.0 * s;
        let field = RectF::new(panel.x + pad, panel.y + 46.0 * s, w - pad * 2.0 - ext_w, 34.0 * s);
        let labels: &[(PromptBtn, &'static str)] = match p.kind {
            PromptKind::CloseAsk => &[(PromptBtn::Save, "Save"), (PromptBtn::Discard, "Don't save"), (PromptBtn::Back, "Keep editing")],
            PromptKind::ReplaceAsk => &[(PromptBtn::Save, "Save"), (PromptBtn::Discard, "Don't save"), (PromptBtn::Back, "Cancel")],
            PromptKind::SaveAs => &[(PromptBtn::Save, "Save"), (PromptBtn::Back, "Cancel")],
        };
        // Laid out right to left so the primary button sits in the corner.
        let bh = 30.0 * s;
        let by = panel.bottom() - 14.0 * s - bh;
        let mut right = panel.right() - pad;
        let mut buttons = Vec::new();
        for (id, label) in labels {
            let bw = (self.fonts.measure(label, 13.0 * s, false) + 28.0 * s).round();
            buttons.push((*id, RectF::new(right - bw, by, bw, bh), *label));
            right -= bw + 8.0 * s;
        }
        Some(PromptLayout { panel, field, buttons })
    }

    fn prompt_event(&mut self, ev: Event, mods: Mods) {
        let Some(layout) = self.prompt_layout() else { return };
        let at = |m: Pt| layout.buttons.iter().find(|(_, r, _)| r.contains(m)).map(|(id, _, _)| *id);
        let Some(p) = self.prompt.as_mut() else { return };
        match ev {
            Event::Text(c) => p.field.insert(c),
            Event::KeyDown(Key::Enter) => self.prompt_choose(PromptBtn::Save),
            Event::KeyDown(Key::Escape) => {
                // Esc keeps its meaning of "get me out of here": leave without saving again.
                let choice = if p.kind == PromptKind::CloseAsk { PromptBtn::Discard } else { PromptBtn::Back };
                self.prompt_choose(choice);
            }
            Event::KeyDown(k) if !mods.ctrl => {
                p.field.key(k);
            }
            Event::MouseMove { x, y } => {
                self.mouse = Pt::new(x, y);
                p.hover = at(self.mouse);
            }
            Event::MouseDown { button: Button::Left, x, y } => {
                let m = Pt::new(x, y);
                self.mouse = m;
                p.pressed = at(m);
                if p.pressed.is_none() {
                    if layout.field.contains(m) {
                        p.field.key(Key::End);
                    } else if !layout.panel.contains(m) {
                        self.prompt_choose(PromptBtn::Back);
                    }
                }
            }
            Event::MouseUp { button: Button::Left, x, y } => {
                let hit = at(Pt::new(x, y));
                let pressed = p.pressed.take();
                if hit.is_some() && hit == pressed {
                    self.prompt_choose(hit.unwrap());
                }
            }
            _ => {}
        }
    }

    fn crop_to_marquee(&mut self) {
        let Some(m) = self.marquee else { return };
        let r = m.round().intersect(&self.doc.crop_rect());
        if r.w < 2 || r.h < 2 {
            return;
        }
        self.commit_text();
        self.begin_change();
        self.doc.crop = Some(r);
        self.end_change();
        self.marquee = None;
        self.sel = None;
        self.fitted = true;
        self.fit();
    }

    fn delete_selected(&mut self) {
        if let Some(i) = self.sel.take() {
            self.edit = None;
            self.begin_change();
            self.doc.items.remove(i);
            self.end_change();
            self.flat_dirty = true;
        }
    }

    fn activate(&mut self, id: BtnId) {
        match id {
            BtnId::Tool(t) => self.set_tool(t),
            BtnId::Color(i) => self.set_color(i),
            BtnId::Width(i) => self.set_width(i),
            BtnId::Undo => self.undo(),
            BtnId::Redo => self.redo(),
            BtnId::Copy => self.copy_and_finish(),
            BtnId::Save => self.open_prompt(PromptKind::SaveAs),
            BtnId::Ocr => {
                let img = self.output_image();
                self.actions.push(Action::Ocr(img));
            }
            BtnId::Pin => {
                let img = self.output_image();
                let r = self.output_rect();
                self.actions.push(Action::Pin(img, (r.x, r.y)));
            }
        }
    }

    // ---- text editing ---------------------------------------------------------------------

    fn commit_text(&mut self) {
        let Some(i) = self.edit.take() else { return };
        if self.doc.items.get(i).is_some_and(|it| it.is_degenerate()) {
            self.doc.items.remove(i);
            self.sel = None;
        }
        self.flat_dirty = true;
        self.end_change();
    }

    fn edit_text(&mut self) -> Option<&mut String> {
        let i = self.edit?;
        match &mut self.doc.items.get_mut(i)?.shape {
            Shape::Text { text, .. } => Some(text),
            _ => None,
        }
    }

    fn on_text(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        let caret = self.caret;
        if let Some(text) = self.edit_text() {
            let at = text.char_indices().nth(caret).map_or(text.len(), |(b, _)| b);
            text.insert(at, c);
            self.caret += 1;
            self.flat_dirty = true;
        }
    }

    fn text_key(&mut self, key: Key, mods: Mods) {
        let caret = self.caret;
        let Some(text) = self.edit_text() else { return };
        let count = text.chars().count();
        let byte = |t: &str, n: usize| t.char_indices().nth(n).map_or(t.len(), |(b, _)| b);
        match key {
            Key::Enter if mods.shift => {
                let at = byte(text, caret);
                text.insert(at, '\n');
                self.caret += 1;
            }
            Key::Enter | Key::Escape => {
                self.commit_text();
                return;
            }
            Key::Backspace if caret > 0 => {
                let at = byte(text, caret - 1);
                text.remove(at);
                self.caret -= 1;
            }
            Key::Delete if caret < count => {
                let at = byte(text, caret);
                text.remove(at);
            }
            Key::Left => self.caret = caret.saturating_sub(1),
            Key::Right => self.caret = (caret + 1).min(count),
            Key::Home => self.caret = 0,
            Key::End => self.caret = count,
            _ => return,
        }
        self.flat_dirty = true;
    }

    // ---- ruler ----------------------------------------------------------------------------

    fn update_ruler(&mut self) {
        self.ruler = None;
        let Some(axis) = self.ruler_axis else { return };
        let ip = self.to_img(self.mouse);
        let crop = self.doc.crop_rect();
        let (x, y) = (ip.x.floor() as i32, ip.y.floor() as i32);
        if crop.contains(x, y) {
            self.ruler = scan_extent(&self.doc.base, crop, x, y, axis == Axis::H);
        }
    }

    // ---- input ----------------------------------------------------------------------------

    pub fn handle(&mut self, ev: Event, mods: Mods) {
        if self.prompt.is_some() {
            // The name panel is modal: nothing behind it reacts until it is answered.
            self.prompt_event(ev, mods);
            return;
        }
        match ev {
            Event::MouseMove { x, y } => self.on_move(Pt::new(x, y), mods),
            Event::MouseDown { button, x, y } => self.on_down(button, Pt::new(x, y), mods),
            Event::MouseUp { button, x, y } => self.on_up(button, Pt::new(x, y)),
            Event::MouseLeave => {
                self.mouse_inside = false;
                self.hover = None;
            }
            Event::Wheel { delta, x, y } => self.on_wheel(delta, Pt::new(x, y), mods),
            Event::KeyDown(k) => self.on_key(k, mods),
            Event::KeyUp(k) => {
                if k == Key::Space {
                    self.space = false;
                }
            }
            Event::Text(c) => self.on_text(c),
        }
    }

    fn on_down(&mut self, button: Button, m: Pt, mods: Mods) {
        self.mouse = m;
        self.mouse_inside = true;
        if !matches!(self.drag, Drag::None) {
            return;
        }
        self.drag_button = button;
        if let Some(id) = self.btn_at(m) {
            if button == Button::Left {
                self.drag = Drag::Button(id);
            }
            return;
        }
        if !self.canvas_rect().to_f().contains(m) {
            return;
        }
        if button != Button::Left || self.space {
            self.drag = Drag::Pan { mouse0: m, pan0: self.pan };
            return;
        }
        let ip = self.to_img(m);
        let tol = self.tol();

        if self.ruler_axis.is_some() {
            // In ruler mode a click stamps the live measurement onto the image.
            if let Some((a, b)) = self.ruler {
                self.begin_change();
                let style = Style { color: RULER, width: (2.0 * self.scale).round() };
                self.doc.items.push(Item::new(Shape::Measure { a, b }, style));
                self.end_change();
                self.flat_dirty = true;
            }
            return;
        }

        if let Some(i) = self.edit {
            if self.doc.items[i].hit(ip, tol, &self.fonts) {
                return;
            }
            self.commit_text();
        }

        if let Some(i) = self.sel {
            if let Some(h) = self.handle_at(i, m) {
                self.begin_change();
                self.drag = Drag::Handle { idx: h, start: self.doc.items[i].shape.clone() };
                return;
            }
        }

        match self.tool {
            Tool::Select => match self.item_at(ip, tol) {
                Some(i) => {
                    self.sel = Some(i);
                    self.marquee = None;
                    self.begin_change();
                    self.drag = Drag::Move { last: ip };
                }
                None => {
                    self.sel = None;
                    self.marquee = None;
                    self.drag = Drag::Marquee { origin: self.snap(ip) };
                }
            },
            Tool::Text => {
                let existing =
                    self.item_at(ip, tol).filter(|&i| matches!(self.doc.items[i].shape, Shape::Text { .. }));
                self.begin_change();
                let i = match existing {
                    Some(i) => i,
                    None => {
                        let style = self.style();
                        let lh = self.fonts.line_metrics(doc::text_px(style.width), false).line_height;
                        let pos = Pt::new(ip.x.round(), (ip.y - lh * 0.5).round());
                        self.doc.items.push(Item::new(Shape::Text { pos, text: String::new() }, style));
                        self.doc.items.len() - 1
                    }
                };
                self.sel = Some(i);
                self.edit = Some(i);
                self.caret = match &self.doc.items[i].shape {
                    Shape::Text { text, .. } => text.chars().count(),
                    _ => 0,
                };
            }
            tool => {
                if let Some(i) = self.sel {
                    if self.doc.items[i].hit(ip, tol, &self.fonts) {
                        self.begin_change();
                        self.drag = Drag::Move { last: ip };
                        return;
                    }
                }
                self.begin_change();
                let style = self.style();
                let p = if tool.is_box() || tool == Tool::Measure { self.snap(ip) } else { ip };
                let zero = RectF::new(p.x, p.y, 0.0, 0.0);
                let shape = match tool {
                    Tool::Arrow => Shape::Arrow { a: p, b: p },
                    Tool::Line => Shape::Line { a: p, b: p },
                    Tool::Measure => Shape::Measure { a: p, b: p },
                    Tool::Highlight => Shape::Highlight { a: p, b: p },
                    Tool::Rect => Shape::Rect { r: zero },
                    Tool::Oval => Shape::Oval { r: zero },
                    Tool::Blur => Shape::Blur { r: zero },
                    Tool::Pixelate => Shape::Pixelate { r: zero },
                    Tool::Spotlight => Shape::Spotlight { r: zero },
                    Tool::Pen => Shape::Freehand { pts: vec![p] },
                    Tool::Counter => {
                        let next = self
                            .doc
                            .items
                            .iter()
                            .filter_map(|it| match it.shape {
                                Shape::Counter { n, .. } => Some(n),
                                _ => None,
                            })
                            .max()
                            .unwrap_or(0)
                            + 1;
                        Shape::Counter { c: p, n: next }
                    }
                    Tool::Select | Tool::Text => unreachable!(),
                };
                self.doc.items.push(Item::new(shape, style));
                self.sel = Some(self.doc.items.len() - 1);
                // A counter is complete on click; dragging just repositions it.
                self.drag = if tool == Tool::Counter { Drag::Move { last: ip } } else { Drag::Create { origin: p } };
                self.flat_dirty = true;
            }
        }
        let _ = mods;
    }

    fn on_move(&mut self, m: Pt, mods: Mods) {
        self.mouse = m;
        self.mouse_inside = true;
        let ip = self.to_img(m);
        match self.drag.clone() {
            Drag::None => {
                self.hover = self.btn_at(m);
                if self.ruler_axis.is_some() {
                    self.update_ruler();
                }
            }
            Drag::Button(_) => self.hover = self.btn_at(m),
            Drag::Pan { mouse0, pan0 } => {
                self.pan = Pt::new((pan0.x + m.x - mouse0.x).round(), (pan0.y + m.y - mouse0.y).round());
                self.fitted = false;
                self.clamp_pan();
            }
            Drag::Create { origin } => self.update_create(origin, ip, mods),
            Drag::Move { last } => {
                let (dx, dy) = ((ip.x - last.x).round(), (ip.y - last.y).round());
                if dx != 0.0 || dy != 0.0 {
                    if let Some(i) = self.sel {
                        self.doc.items[i].translate(dx, dy);
                        self.flat_dirty = true;
                    }
                    self.drag = Drag::Move { last: Pt::new(last.x + dx, last.y + dy) };
                }
            }
            Drag::Handle { idx, start } => {
                if let Some(i) = self.sel {
                    let boxy = start_is_box(&start);
                    let mut p = if boxy { self.snap(ip) } else { ip };
                    if mods.shift {
                        p = match &start {
                            Shape::Arrow { a, b } | Shape::Line { a, b } | Shape::Highlight { a, b } | Shape::Measure { a, b } => {
                                snap_angle(if idx == 0 { *b } else { *a }, p)
                            }
                            _ => p,
                        };
                    }
                    self.doc.items[i].drag_handle(idx, p, &start);
                    self.flat_dirty = true;
                }
            }
            Drag::Marquee { origin } => {
                let crop = self.doc.crop_rect().to_f();
                let p = self.snap(ip);
                let p = Pt::new(p.x.clamp(crop.x, crop.right()), p.y.clamp(crop.y, crop.bottom()));
                let o = Pt::new(origin.x.clamp(crop.x, crop.right()), origin.y.clamp(crop.y, crop.bottom()));
                let r = RectF::from_pts(o, p);
                self.marquee = if r.w >= 1.0 && r.h >= 1.0 { Some(r) } else { None };
            }
        }
    }

    fn update_create(&mut self, origin: Pt, ip: Pt, mods: Mods) {
        let Some(i) = self.sel else { return };
        let snapped = self.snap(ip);
        let min_step = 1.5 / self.zoom.max(1.0);
        match &mut self.doc.items[i].shape {
            Shape::Arrow { a, b } | Shape::Line { a, b } => {
                *a = origin;
                *b = if mods.shift { snap_angle(origin, ip) } else { ip };
            }
            Shape::Measure { a, b } => {
                *a = origin;
                *b = if mods.shift { snap_angle(origin, snapped) } else { snapped };
            }
            Shape::Highlight { a, b } => {
                *a = origin;
                // Highlighting text is nearly always horizontal, so level out small wobbles.
                let level = (ip.y - origin.y).abs() < (ip.x - origin.x).abs() * 0.15;
                *b = if mods.shift {
                    snap_angle(origin, ip)
                } else if level {
                    Pt::new(ip.x, origin.y)
                } else {
                    ip
                };
            }
            Shape::Rect { r } | Shape::Oval { r } | Shape::Blur { r } | Shape::Pixelate { r } | Shape::Spotlight { r } => {
                let mut p = snapped;
                if mods.shift {
                    let side = (p.x - origin.x).abs().max((p.y - origin.y).abs());
                    p = Pt::new(
                        origin.x + side * (p.x - origin.x).signum(),
                        origin.y + side * (p.y - origin.y).signum(),
                    );
                }
                *r = RectF::from_pts(origin, p);
            }
            Shape::Freehand { pts } => {
                if pts.last().map_or(true, |l| l.dist(ip) >= min_step) {
                    pts.push(ip);
                }
            }
            Shape::Text { .. } | Shape::Counter { .. } => {}
        }
        self.flat_dirty = true;
    }

    fn on_up(&mut self, button: Button, m: Pt) {
        self.mouse = m;
        if matches!(self.drag, Drag::None) || button != self.drag_button {
            return;
        }
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Button(id) => {
                if self.btn_at(m) == Some(id) {
                    self.activate(id);
                }
            }
            Drag::Create { .. } => {
                if let Some(i) = self.sel {
                    if self.doc.items[i].is_degenerate() {
                        self.doc.items.remove(i);
                        self.sel = None;
                    }
                }
                self.flat_dirty = true;
                self.end_change();
            }
            Drag::Move { .. } | Drag::Handle { .. } => self.end_change(),
            Drag::Marquee { .. } => {
                if self.marquee.is_some_and(|r| r.w < 2.0 || r.h < 2.0) {
                    self.marquee = None;
                }
            }
            Drag::Pan { .. } | Drag::None => {}
        }
        self.hover = self.btn_at(m);
    }

    fn on_wheel(&mut self, delta: f32, m: Pt, mods: Mods) {
        if !self.canvas_rect().to_f().contains(m) || delta == 0.0 {
            return;
        }
        // A tall document scrolls with the wheel, as anyone would expect; Ctrl still zooms.
        let zooms = mods.ctrl || (self.wheel_zooms && !self.tall && !mods.shift);
        if zooms {
            self.zoom_step(m, delta > 0.0);
        } else {
            let step = delta * 80.0 * self.scale;
            // Shift normally means sideways, except where the plain wheel is taken by zooming.
            if mods.shift && !self.wheel_zooms {
                self.pan.x += step;
                self.fitted = false;
                self.clamp_pan();
            } else {
                self.scroll_view(step);
            }
        }
        if self.ruler_axis.is_some() {
            self.update_ruler();
        }
    }

    fn on_key(&mut self, key: Key, mods: Mods) {
        if self.edit.is_some() {
            self.text_key(key, mods);
            return;
        }
        let center = self.canvas_rect().to_f().center();
        let anchor = if self.mouse_inside && self.canvas_rect().to_f().contains(self.mouse) { self.mouse } else { center };
        if mods.ctrl {
            match key {
                Key::Char('Z') if mods.shift => self.redo(),
                Key::Char('Z') => self.undo(),
                Key::Char('Y') => self.redo(),
                Key::Char('C') => self.copy_and_finish(),
                Key::Char('S') if mods.shift => {
                    let img = self.document_image();
                    self.actions.push(Action::SaveAs { img, name: self.name.clone() });
                }
                Key::Char('S') => self.save_now(),
                Key::Char('O') => {
                    self.commit_text();
                    self.actions.push(Action::OpenFile);
                }
                Key::Char('V') if mods.shift => {
                    self.commit_text();
                    self.actions.push(Action::OpenClipboard);
                }
                Key::Char('P') => self.activate(BtnId::Pin),
                Key::Char('T') => self.activate(BtnId::Ocr),
                Key::Char('W') => self.request_close(),
                Key::Char('0') => self.zoom_at(center, 1.0),
                Key::Char('1') => {
                    self.fitted = true;
                    self.fit();
                }
                Key::Plus => self.zoom_step(anchor, true),
                Key::Minus => self.zoom_step(anchor, false),
                _ => {}
            }
            return;
        }
        match key {
            Key::Escape => self.escape(),
            Key::Enter => self.crop_to_marquee(),
            Key::Delete | Key::Backspace => self.delete_selected(),
            Key::Space => self.space = true,
            Key::Plus => self.zoom_step(anchor, true),
            Key::Minus => self.zoom_step(anchor, false),
            Key::Tab => {
                self.ensure_flat();
                let ip = self.to_img(self.mouse);
                if let Some(c) = self.flat.pixel(ip.x.floor() as i32, ip.y.floor() as i32) {
                    self.actions.push(Action::CopyText(c.hex()));
                    self.toast(format!("Copied {}", c.hex()));
                }
            }
            Key::Left | Key::Right | Key::Up | Key::Down => self.arrow_key(key, mods),
            Key::PageDown | Key::PageUp => {
                let page = self.canvas_rect().h as f32 * 0.85;
                self.scroll_view(if key == Key::PageDown { -page } else { page });
            }
            Key::Home | Key::End => {
                // Far enough to hit the stop at either end.
                let all = self.view_rect(self.doc.crop_rect().to_f()).h + self.canvas_rect().h as f32;
                self.scroll_view(if key == Key::End { -all } else { all });
            }
            Key::Char(c @ '1'..='3') => self.set_width(c as usize - '1' as usize),
            Key::Char(c) => {
                if let Some(t) = Tool::from_key(c) {
                    self.set_tool(t);
                }
            }
            _ => {}
        }
    }

    fn arrow_key(&mut self, key: Key, mods: Mods) {
        let step = if mods.shift { 10.0 } else { 1.0 };
        let (dx, dy) = match key {
            Key::Left => (-step, 0.0),
            Key::Right => (step, 0.0),
            Key::Up => (0.0, -step),
            _ => (0.0, step),
        };
        if let Some(i) = self.sel {
            self.begin_change();
            self.doc.items[i].translate(dx, dy);
            self.end_change();
            self.flat_dirty = true;
        } else if let Some(m) = self.marquee {
            let crop = self.doc.crop_rect().to_f();
            let x = (m.x + dx).clamp(crop.x, crop.right() - m.w);
            let y = (m.y + dy).clamp(crop.y, crop.bottom() - m.h);
            self.marquee = Some(RectF::new(x, y, m.w, m.h));
        } else {
            // With nothing selected the arrow keys measure the element under the cursor.
            self.ruler_axis = Some(if dx != 0.0 { Axis::H } else { Axis::V });
            self.update_ruler();
        }
    }

    fn escape(&mut self) {
        if matches!(self.drag, Drag::Create { .. }) {
            if let Some(i) = self.sel.take() {
                self.doc.items.remove(i);
            }
            self.drag = Drag::None;
            self.pending = None;
            self.flat_dirty = true;
        } else if self.ruler_axis.is_some() {
            self.ruler_axis = None;
            self.ruler = None;
        } else if self.sel.is_some() {
            self.sel = None;
        } else if self.marquee.is_some() {
            self.marquee = None;
        } else {
            if self.esc_copies {
                self.copy();
            }
            self.request_close();
        }
    }

    pub fn cursor(&self) -> Cursor {
        let m = self.mouse;
        if let Some(layout) = self.prompt_layout() {
            return if layout.buttons.iter().any(|(_, r, _)| r.contains(m)) {
                Cursor::Hand
            } else if layout.field.contains(m) {
                Cursor::Text
            } else {
                Cursor::Arrow
            };
        }
        match &self.drag {
            Drag::Pan { .. } => return Cursor::Move,
            Drag::Move { .. } => return Cursor::Move,
            Drag::Button(_) => return Cursor::Hand,
            _ => {}
        }
        if self.btn_at(m).is_some() {
            return Cursor::Hand;
        }
        if !self.canvas_rect().to_f().contains(m) {
            return Cursor::Arrow;
        }
        if self.space {
            return Cursor::Move;
        }
        if self.ruler_axis.is_some() {
            return Cursor::Cross;
        }
        let ip = self.to_img(m);
        if let Some(i) = self.sel {
            if self.edit.is_none() {
                if let Some(h) = self.handle_at(i, m) {
                    return match (self.doc.items[i].handles().len(), h) {
                        (8, 0) | (8, 4) => Cursor::SizeNWSE,
                        (8, 2) | (8, 6) => Cursor::SizeNESW,
                        (8, 1) | (8, 5) => Cursor::SizeNS,
                        (8, _) => Cursor::SizeWE,
                        _ => Cursor::Cross,
                    };
                }
                if self.tool != Tool::Text && self.doc.items[i].hit(ip, self.tol(), &self.fonts) {
                    return Cursor::Move;
                }
            }
        }
        match self.tool {
            Tool::Select if self.item_at(ip, self.tol()).is_some() => Cursor::Move,
            Tool::Text => Cursor::Text,
            _ => Cursor::Cross,
        }
    }

    // ---- painting -------------------------------------------------------------------------

    /// Paint the whole editor into `buf`, which must be `w * h * 4` bytes of BGRA.
    pub fn render(&mut self, buf: &mut [u8]) {
        if buf.len() != self.w as usize * self.h as usize * 4 {
            return;
        }
        self.ensure_flat();
        let mut cv = Canvas::new(buf, self.w, self.h);
        self.paint_canvas(&mut cv);
        self.paint_chrome(&mut cv);
        self.paint_prompt(&mut cv);
    }

    fn paint_prompt(&self, cv: &mut Canvas) {
        let (Some(p), Some(layout)) = (self.prompt.as_ref(), self.prompt_layout()) else { return };
        let s = self.scale;
        let fonts = &*self.fonts;
        cv.dim(self.canvas_rect());
        let panel = layout.panel;
        cv.rounded_rect(panel.inflate(1.0), 11.0 * s, Rgba::rgb(0x4A, 0x4E, 0x58));
        cv.rounded_rect(panel, 10.0 * s, Rgba::rgb(0x2A, 0x2C, 0x32));

        let pad = 18.0 * s;
        let title = match p.kind {
            PromptKind::CloseAsk => "Save the edited picture?",
            PromptKind::ReplaceAsk => "Save the edited picture first?",
            PromptKind::SaveAs => "Save picture as",
        };
        cv.text(fonts, panel.x + pad, panel.y + 30.0 * s, title, 14.0 * s, true, FG);

        p.field.draw(cv, fonts, layout.field, 13.0 * s, s, FG, Rgba::rgb(0x17, 0x18, 0x1B), ACCENT);
        let lm = fonts.line_metrics(13.0 * s, false);
        let base = layout.field.y + (layout.field.h - (lm.ascent + lm.descent)) * 0.5 + lm.ascent;
        cv.text(fonts, layout.field.right() + 8.0 * s, base, &format!(".{}", self.ext), 13.0 * s, false, FG_DIM);

        if !self.save_hint.is_empty() {
            let hint = format!("Saves to {}", self.save_hint);
            // Folder paths can be long; keep both ends so the drive and the folder stay readable.
            let hint = crate::settings_ui::elide_middle(fonts, &hint, 11.5 * s, panel.w - pad * 2.0);
            let clip = RectF::new(panel.x + pad, layout.field.bottom(), panel.w - pad * 2.0, 26.0 * s).to_i();
            cv.text_clipped(fonts, clip, panel.x + pad, layout.field.bottom() + 19.0 * s, &hint, 11.5 * s, false, FG_DIM);
        }

        for (id, r, label) in &layout.buttons {
            let primary = *id == PromptBtn::Save;
            let hot = p.hover == Some(*id);
            let bg = match (primary, hot) {
                (true, false) => ACCENT,
                (true, true) => ACCENT_HOT,
                (false, false) => HOVER,
                (false, true) => Rgba::rgb(0x4A, 0x4E, 0x58),
            };
            cv.rounded_rect(*r, 7.0 * s, bg);
            let tw = fonts.measure(label, 13.0 * s, false);
            let base = r.y + (r.h - (lm.ascent + lm.descent)) * 0.5 + lm.ascent;
            cv.text(fonts, r.x + (r.w - tw) * 0.5, base, label, 13.0 * s, primary, if primary { Rgba::WHITE } else { FG });
        }
    }

    fn paint_canvas(&self, cv: &mut Canvas) {
        let s = self.scale;
        let fonts = &*self.fonts;
        let area = self.canvas_rect();
        let crop = self.doc.crop_rect();
        cv.fill(area, BG);

        let img_view = self.view_rect(crop.to_f()).round();
        cv.frame(img_view.inflate(1).intersect(&area.inflate(1)), 1, Rgba::rgb(0x08, 0x08, 0x09));
        blit_scaled(cv.buf, cv.w, cv.h, area, &self.flat, crop, self.pan.x, self.pan.y, self.zoom);

        if self.zoom >= 10.0 {
            let grid = Rgba::rgba(128, 128, 128, 48);
            let vis = img_view.intersect(&area);
            let first_x = ((vis.x as f32 - self.pan.x) / self.zoom).ceil() as i32;
            let last_x = ((vis.right() as f32 - self.pan.x) / self.zoom).floor() as i32;
            for ix in first_x..=last_x {
                let vx = (self.pan.x + ix as f32 * self.zoom).round() as i32;
                cv.fill(RectI::new(vx, vis.y, 1, vis.h), grid);
            }
            let first_y = ((vis.y as f32 - self.pan.y) / self.zoom).ceil() as i32;
            let last_y = ((vis.bottom() as f32 - self.pan.y) / self.zoom).floor() as i32;
            for iy in first_y..=last_y {
                let vy = (self.pan.y + iy as f32 * self.zoom).round() as i32;
                cv.fill(RectI::new(vis.x, vy, vis.w, 1), grid);
            }
        }

        if let Some(m) = self.marquee {
            let v = self.view_rect(m).round();
            let vc = v.intersect(&area);
            if vc.is_empty() {
                cv.dim(area);
            } else {
                cv.dim(RectI::new(area.x, area.y, area.w, vc.y - area.y));
                cv.dim(RectI::new(area.x, vc.bottom(), area.w, area.bottom() - vc.bottom()));
                cv.dim(RectI::new(area.x, vc.y, vc.x - area.x, vc.h));
                cv.dim(RectI::new(vc.right(), vc.y, area.right() - vc.right(), vc.h));
            }
            cv.frame(v.inflate(2), 1, Rgba::rgba(0, 0, 0, 150));
            cv.frame(v.inflate(1), 1, Rgba::WHITE);
            let label = format!("{} × {}", m.w.round() as i32, m.h.round() as i32);
            let px = 12.0 * s;
            let (lw, lh) = label_size(fonts, &label, px);
            let mut ly = v.y as f32 - lh - 6.0 * s;
            if ly < area.y as f32 + 2.0 {
                ly = v.y as f32 + 6.0 * s;
            }
            let lx = (v.x as f32).clamp(area.x as f32 + 2.0, (area.right() as f32 - lw - 2.0).max(area.x as f32 + 2.0));
            cv.label(fonts, lx, ly, &label, px, Rgba::WHITE, Rgba::rgba(0, 0, 0, 200));
        }

        if let Some(i) = self.sel.filter(|&i| i < self.doc.items.len()) {
            let it = &self.doc.items[i];
            let handles = it.handles();
            let line = (1.0 * s).max(1.0);
            if handles.len() != 2 {
                let b = self.view_rect(it.bounds(fonts)).inflate(if handles.is_empty() { 4.0 * s } else { 0.0 });
                cv.rounded_rect_stroke(b, if handles.is_empty() { 4.0 * s } else { 0.0 }, line, ACCENT);
            }
            if self.edit.is_none() {
                for h in handles {
                    let v = self.to_view(h);
                    cv.circle(v, 4.5 * s, Rgba::WHITE);
                    cv.circle_stroke(v, 4.5 * s, 1.5 * s, ACCENT);
                }
            }
        }

        if let Some(i) = self.edit {
            if let Some(Item { shape: Shape::Text { pos, text }, style }) = self.doc.items.get(i) {
                let px = doc::text_px(style.width);
                let lm = fonts.line_metrics(px, false);
                let before: String = text.chars().take(self.caret).collect();
                let line_no = before.matches('\n').count();
                let last = before.rsplit('\n').next().unwrap_or("");
                let x = pos.x + fonts.measure(last, px, false);
                let y = pos.y + lm.line_height * line_no as f32;
                let top = self.to_view(Pt::new(x, y));
                let bottom = self.to_view(Pt::new(x, y + lm.line_height));
                cv.line(top, bottom, (1.5 * s).max(1.0), style.color);
            }
        }

        if let Some((a, b)) = self.ruler {
            let (va, vb) = (self.to_view(a), self.to_view(b));
            let horizontal = (a.y - b.y).abs() < 0.01;
            let t = 6.0 * s;
            let lw = (1.5 * s).max(1.0);
            cv.line(va, vb, lw, RULER);
            for p in [va, vb] {
                if horizontal {
                    cv.line(p.offset(0.0, -t), p.offset(0.0, t), lw, RULER);
                } else {
                    cv.line(p.offset(-t, 0.0), p.offset(t, 0.0), lw, RULER);
                }
            }
            let label = format!("{} px", doc::measure_label(a, b));
            let px = 12.0 * s;
            let (lw2, lh) = label_size(fonts, &label, px);
            let mid = va.lerp(vb, 0.5);
            let (lx, ly) = if horizontal { (mid.x - lw2 * 0.5, mid.y - lh - t - 2.0) } else { (mid.x + t + 4.0, mid.y - lh * 0.5) };
            cv.label(fonts, lx, ly, &label, px, Rgba::WHITE, RULER);
        }

        if let Some((msg, _)) = &self.toast {
            let px = 13.0 * s;
            let (tw, th) = label_size(fonts, msg, px);
            let x = area.x as f32 + (area.w as f32 - tw) * 0.5;
            let y = area.bottom() as f32 - th - 18.0 * s;
            cv.label(fonts, x, y, msg, px, Rgba::WHITE, Rgba::rgba(20, 20, 22, 235));
        }
    }

    fn paint_chrome(&self, cv: &mut Canvas) {
        let s = self.scale;
        let fonts = &*self.fonts;
        let th = self.toolbar_h();
        let bh = self.bottom_h();
        cv.fill(RectI::new(0, 0, self.w, th), BAR);
        cv.fill(RectI::new(0, th - 1, self.w, 1), BAR_EDGE);
        cv.fill(RectI::new(0, self.h - bh, self.w, bh), BAR);
        cv.fill(RectI::new(0, self.h - bh, self.w, 1), BAR_EDGE);

        let pressed = match self.drag {
            Drag::Button(id) => Some(id),
            _ => None,
        };
        for b in &self.buttons {
            let hovered = self.hover == Some(b.id) && (pressed.is_none() || pressed == Some(b.id));
            match b.id {
                BtnId::Tool(t) => {
                    let active = self.tool == t;
                    if active {
                        cv.rounded_rect(b.r, 7.0 * s, ACCENT);
                    } else if hovered {
                        cv.rounded_rect(b.r, 7.0 * s, HOVER);
                    }
                    draw_icon(cv, t.icon(), b.r.inflate(-7.0 * s), if active { Rgba::WHITE } else { FG });
                }
                BtnId::Undo | BtnId::Redo | BtnId::Ocr | BtnId::Pin | BtnId::Copy | BtnId::Save => {
                    let enabled = match b.id {
                        BtnId::Undo => !self.undo.is_empty(),
                        BtnId::Redo => !self.redo.is_empty(),
                        _ => true,
                    };
                    if hovered && enabled {
                        cv.rounded_rect(b.r, 7.0 * s, HOVER);
                    }
                    let icon = match b.id {
                        BtnId::Undo => Icon::Undo,
                        BtnId::Redo => Icon::Redo,
                        BtnId::Ocr => Icon::Ocr,
                        BtnId::Pin => Icon::Pin,
                        BtnId::Copy => Icon::Copy,
                        _ => Icon::Save,
                    };
                    draw_icon(cv, icon, b.r.inflate(-7.0 * s), if enabled { FG } else { DISABLED });
                }
                BtnId::Color(i) => {
                    let c = b.r.center();
                    let rad = b.r.w * 0.5;
                    if self.color_idx == i {
                        cv.circle_stroke(c, rad + 2.0 * s, 1.6 * s, FG);
                    } else if hovered {
                        cv.circle_stroke(c, rad + 2.0 * s, 1.2 * s, FG_DIM);
                    }
                    cv.circle(c, rad - 1.0 * s, PALETTE[i]);
                    // Dark swatches vanish into the bar without a rim.
                    if PALETTE[i].luminance() < 0.05 {
                        cv.circle_stroke(c, rad - 1.0 * s, 1.0 * s, DISABLED);
                    }
                }
                BtnId::Width(i) => {
                    if self.width_idx == i {
                        cv.rounded_rect(b.r, 6.0 * s, HOVER);
                    } else if hovered {
                        cv.rounded_rect(b.r, 6.0 * s, Rgba::rgb(0x2F, 0x32, 0x39));
                    }
                    cv.circle(b.r.center(), (1.5 + WIDTHS[i] * 0.75) * s, if self.width_idx == i { FG } else { FG_DIM });
                }
            }
        }

        // Separators between the button groups.
        let sep = |cv: &mut Canvas, after: BtnId, gap: f32| {
            if let Some(b) = self.buttons.iter().find(|b| b.id == after) {
                let x = (b.r.x - gap * s).round() as i32;
                cv.fill(RectI::new(x, b.r.y as i32 + (6.0 * s) as i32, 1, (b.r.h - 12.0 * s) as i32), HOVER);
            }
        };
        sep(cv, BtnId::Ocr, 6.0);
        sep(cv, BtnId::Width(0), 9.0);

        self.paint_status(cv);

        if let (Some(id), Drag::None) = (self.hover, &self.drag) {
            let tip = match id {
                BtnId::Tool(t) => Some(format!("{}   {}", t.label(), t.key())),
                BtnId::Undo => Some("Undo   Ctrl+Z".to_string()),
                BtnId::Redo => Some("Redo   Ctrl+Y".to_string()),
                BtnId::Ocr => Some("Copy text (OCR)   Ctrl+T".to_string()),
                BtnId::Pin => Some("Pin to screen   Ctrl+P".to_string()),
                BtnId::Copy => Some("Copy   Ctrl+C".to_string()),
                BtnId::Save => Some("Save with a name…   Ctrl+S saves now".to_string()),
                BtnId::Width(i) => Some(format!("Thickness   {}", i + 1)),
                BtnId::Color(_) => None,
            };
            if let (Some(tip), Some(b)) = (tip, self.buttons.iter().find(|b| b.id == id)) {
                let px = 12.0 * s;
                let (tw, tip_h) = label_size(fonts, &tip, px);
                let x = (b.r.x + b.r.w * 0.5 - tw * 0.5).clamp(4.0, (self.w as f32 - tw - 4.0).max(4.0));
                let y = if b.r.y < th as f32 { b.r.bottom() + 8.0 * s } else { b.r.y - tip_h - 8.0 * s };
                cv.label(fonts, x, y, &tip, px, FG, Rgba::rgb(0x0E, 0x0F, 0x11));
            }
        }
    }

    /// Right-aligned readout in the bottom bar: size, zoom, cursor position and pixel colour.
    fn paint_status(&self, cv: &mut Canvas) {
        let s = self.scale;
        let fonts = &*self.fonts;
        let bh = self.bottom_h();
        let px = 12.0 * s;
        let lm = fonts.line_metrics(px, false);
        let baseline = (self.h - bh) as f32 + (bh as f32 - (lm.ascent + lm.descent)) * 0.5 + lm.ascent;
        let left_limit = self.buttons.iter().map(|b| if b.r.y > self.toolbar_h() as f32 { b.r.right() } else { 0.0 }).fold(0.0, f32::max)
            + 16.0 * s;
        let mut x = self.w as f32 - 12.0 * s;
        let clip = RectI::new(left_limit as i32, self.h - bh, self.w - left_limit as i32, bh);

        let crop = self.doc.crop_rect();
        let mut parts: Vec<(String, Rgba)> = Vec::new();
        let ip = self.to_img(self.mouse);
        let (ix, iy) = (ip.x.floor() as i32, ip.y.floor() as i32);
        let over = self.mouse_inside && self.canvas_rect().to_f().contains(self.mouse) && crop.contains(ix, iy);
        let pixel = if over { self.flat.pixel(ix, iy) } else { None };
        if let Some(c) = pixel {
            parts.push((c.hex(), FG));
        }
        if over {
            parts.push((format!("{}, {}", ix - crop.x, iy - crop.y), FG_DIM));
        }
        parts.push((format!("{}%", (self.zoom * 100.0).round() as i32), FG_DIM));
        parts.push((format!("{} × {}", crop.w, crop.h), FG));

        for (n, (text, color)) in parts.iter().enumerate() {
            let w = fonts.measure(text, px, false);
            x -= w;
            cv.text_clipped(fonts, clip, x, baseline, text, px, false, *color);
            if n == 0 {
                if let Some(c) = pixel {
                    // Swatch for the pixel under the cursor, just left of its hex value.
                    let sw = (12.0 * s).round();
                    x -= sw + 6.0 * s;
                    let r = RectF::new(x.round(), ((self.h - bh) as f32 + (bh as f32 - sw) * 0.5).round(), sw, sw);
                    if r.x >= left_limit {
                        cv.rounded_rect(r.inflate(1.0), 3.0 * s, FG_DIM);
                        cv.rounded_rect(r, 2.0 * s, c);
                    }
                }
            }
            x -= 16.0 * s;
        }
    }
}

fn start_is_box(s: &Shape) -> bool {
    matches!(s, Shape::Rect { .. } | Shape::Oval { .. } | Shape::Blur { .. } | Shape::Pixelate { .. } | Shape::Spotlight { .. })
}

/// Constrain `p` so that the line from `origin` runs at a multiple of 45 degrees.
fn snap_angle(origin: Pt, p: Pt) -> Pt {
    let (dx, dy) = (p.x - origin.x, p.y - origin.y);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.001 {
        return p;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let ang = (dy.atan2(dx) / step).round() * step;
    Pt::new(origin.x + len * ang.cos(), origin.y + len * ang.sin())
}

/// Measure the run of similar-coloured pixels through (`x`, `y`) along one axis. Returns the two
/// end points on pixel edges, through the centre of the scanned row or column.
pub fn scan_extent(img: &Image, bounds: RectI, x: i32, y: i32, horizontal: bool) -> Option<(Pt, Pt)> {
    let bounds = bounds.intersect(&img.rect());
    if !bounds.contains(x, y) {
        return None;
    }
    let c0 = img.pixel(x, y)?;
    let same = |px: i32, py: i32| {
        img.pixel(px, py).is_some_and(|c| {
            (c.r as i32 - c0.r as i32).abs() <= RULER_TOLERANCE
                && (c.g as i32 - c0.g as i32).abs() <= RULER_TOLERANCE
                && (c.b as i32 - c0.b as i32).abs() <= RULER_TOLERANCE
        })
    };
    if horizontal {
        let (mut x0, mut x1) = (x, x);
        while x0 - 1 >= bounds.x && same(x0 - 1, y) {
            x0 -= 1;
        }
        while x1 + 1 < bounds.right() && same(x1 + 1, y) {
            x1 += 1;
        }
        Some((Pt::new(x0 as f32, y as f32 + 0.5), Pt::new((x1 + 1) as f32, y as f32 + 0.5)))
    } else {
        let (mut y0, mut y1) = (y, y);
        while y0 - 1 >= bounds.y && same(x, y0 - 1) {
            y0 -= 1;
        }
        while y1 + 1 < bounds.bottom() && same(x, y1 + 1) {
            y1 += 1;
        }
        Some((Pt::new(x as f32 + 0.5, y0 as f32), Pt::new(x as f32 + 0.5, (y1 + 1) as f32)))
    }
}
