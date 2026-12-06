//! Cropmark: a fast, lightweight screenshot and annotation tool.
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
pub mod imagefile;
pub mod input;
#[cfg(windows)]
pub mod ocr;
pub mod overlay;
pub mod settings;
pub mod settings_ui;
pub mod sha256;
pub mod stitch;
pub mod textfield;
pub mod theme;
pub mod update;
#[cfg(windows)]
pub mod wic;

/// Version from Cargo.toml.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Number of the automated build this binary came from, or 0 for a local build.
pub fn build_number() -> u64 {
    env!("CROPMARK_BUILD").parse().unwrap_or(0)
}
