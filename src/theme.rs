//! Colours shared by every window, so the app reads as one piece.

use crate::color::Rgba;

pub const BG: Rgba = Rgba::rgb(0x17, 0x18, 0x1B);
pub const BAR: Rgba = Rgba::rgb(0x25, 0x27, 0x2C);
pub const BAR_EDGE: Rgba = Rgba::rgb(0x10, 0x11, 0x13);
pub const HOVER: Rgba = Rgba::rgb(0x3A, 0x3D, 0x45);
pub const ROW_HOVER: Rgba = Rgba::rgb(0x1F, 0x21, 0x25);
pub const ACCENT: Rgba = Rgba::rgb(0x2F, 0x7C, 0xF6);
pub const ACCENT_HOT: Rgba = Rgba::rgb(0x4B, 0x90, 0xFF);
pub const FG: Rgba = Rgba::rgb(0xE3, 0xE5, 0xEA);
pub const FG_DIM: Rgba = Rgba::rgb(0x98, 0x9D, 0xA8);
pub const DISABLED: Rgba = Rgba::rgb(0x5A, 0x5E, 0x68);
pub const WARN: Rgba = Rgba::rgb(0xF0, 0xB3, 0x54);
