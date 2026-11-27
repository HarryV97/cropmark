//! Glint: a fast, lightweight screenshot and annotation tool.
//!
//! Everything in this library is platform-independent and renders in software, so the whole UI
//! can be driven and inspected headlessly. The Windows shell lives in the binary.

pub mod color;
pub mod doc;
pub mod draw;
pub mod editor;
pub mod encode;
pub mod font;
pub mod geom;
pub mod icons;
pub mod image;
pub mod input;
pub mod overlay;
pub mod settings;
