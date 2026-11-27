//! Platform-neutral input events. The Windows shell translates messages into these, and tests
//! and the headless renderer feed them directly.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    pub const NONE: Mods = Mods { ctrl: false, shift: false, alt: false };
    pub const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
    pub const SHIFT: Mods = Mods { ctrl: false, shift: true, alt: false };
    pub const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A letter (always upper case) or digit key, regardless of keyboard state.
    Char(char),
    Escape,
    Enter,
    Tab,
    Space,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Plus,
    Minus,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    MouseMove { x: f32, y: f32 },
    MouseDown { button: Button, x: f32, y: f32 },
    MouseUp { button: Button, x: f32, y: f32 },
    MouseLeave,
    /// `delta` is in wheel notches, positive when rolled away from the user.
    Wheel { delta: f32, x: f32, y: f32 },
    KeyDown(Key),
    KeyUp(Key),
    /// A character produced by the keyboard layout, for text entry.
    Text(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Arrow,
    Cross,
    Hand,
    Move,
    Text,
    SizeNWSE,
    SizeNESW,
    SizeWE,
    SizeNS,
}
