# Glint

A fast, lightweight screenshot and annotation tool for Windows, written in Rust.

Glint lives in the system tray. A hotkey freezes the screen, you drag out a region, and it opens
in an editor where you can annotate, measure and inspect pixels. `Esc` copies the result and gets
out of the way.

- One native executable, about 1.2 MB, no installer and no runtime to install.
- No GPU, no web view: everything is drawn in software into a plain Win32 window.
- Per-monitor DPI aware.

"Glint" is a working name. It is set in `Cargo.toml`, `src/win/mod.rs` (`APP_NAME`) and `assets/`.

## Download

The newest build is on the repository's **Releases** page, under *Latest build*: one file,
`glint.exe`. It is rebuilt automatically from every push to `main`.

The executable is not code-signed, so the first time you run it Windows shows "Windows protected
your PC". Choose *More info*, then *Run anyway*.

## Status

Version 0.1. The capture → annotate → copy/save loop works end to end.

How it has been verified so far: the unit and behaviour tests pass on Linux and on a Windows
runner, and the Windows executable has been driven with real mouse and keyboard input under Wine
(hotkeys, area capture, editing, save, clipboard, pin, tray menu). **The interface has not yet
been used on a real Windows desktop**, so anything Wine cannot reproduce is unverified: capture speed, mixed-DPI multi-monitor setups, HDR
displays, and how the hotkeys coexist with other software.

## Using it

Run `glint.exe`. An icon appears in the tray; click it for the menu.

### Global shortcuts

| Shortcut       | Action                                   |
| -------------- | ---------------------------------------- |
| `Ctrl+Shift+1` | Capture the screen under the cursor      |
| `Ctrl+Shift+2` | Capture an area                          |
| `Ctrl+Shift+3` | Capture the active window                |
| `Ctrl+Shift+4` | Repeat the last area                     |
| `Ctrl+Shift+5` | Capture the screen after a 3 s delay     |

All of them can be changed (see Settings).

### While selecting an area

| Input            | Action                                             |
| ---------------- | -------------------------------------------------- |
| Drag             | Select a rectangle                                 |
| `Shift` + drag   | Constrain to a square                              |
| `Space` + drag   | Move the rectangle instead of resizing it          |
| `Space`          | Switch to picking a window (and back)              |
| `Enter`          | Capture the whole monitor                          |
| Arrow keys       | Nudge the cursor 1 px (`Shift`: 10 px)             |
| `L`              | Toggle the magnifier                               |
| `Esc`, right-click | Cancel                                           |

### In the editor

| Key | Tool            | Key | Tool         |
| --- | --------------- | --- | ------------ |
| `V` | Select / crop   | `T` | Text         |
| `A` | Arrow           | `N` | Step counter |
| `L` | Line            | `B` | Blur         |
| `R` | Rectangle       | `X` | Pixelate     |
| `O` | Oval            | `S` | Spotlight    |
| `F` | Freehand        | `M` | Measure      |
| `H` | Highlighter     |     |              |

| Input                         | Action                                                       |
| ----------------------------- | ------------------------------------------------------------ |
| `Esc`                         | Deselect; with nothing selected, copy and close              |
| `Ctrl+C`                      | Copy (only the selected region if there is one)              |
| `Ctrl+S` / `Ctrl+Shift+S`     | Save to the screenshots folder / save as                     |
| `Ctrl+P`                      | Pin to the screen as a floating window                       |
| `Ctrl+Z` / `Ctrl+Y`           | Undo / redo                                                  |
| Drag with `V`, then `Enter`   | Crop to the selection                                        |
| `Delete`                      | Delete the selected annotation                               |
| `1` `2` `3`                   | Stroke thickness                                             |
| `Shift` while drawing         | Square / 45° constraint                                      |
| Arrow keys, nothing selected  | Ruler: measure the element under the cursor; click to stamp  |
| Arrow keys, item selected     | Nudge 1 px (`Shift`: 10 px)                                  |
| `Tab`                         | Copy the colour under the cursor as hex                      |
| Wheel, `+` / `-`              | Zoom at the cursor (a pixel grid appears from 1200%)         |
| `Ctrl+0` / `Ctrl+1`           | 100% / fit                                                   |
| Right-drag, `Space` + drag    | Pan                                                          |

Each tool remembers its own colour and thickness. Blur, pixelate, spotlight and crop are
non-destructive: they can be moved, resized, deleted or undone until the image is exported.

Pinned images: drag to move, scroll to resize, right-click for a menu, double-click or `Esc` to
dismiss.

### Settings

Stored in `%APPDATA%\Glint\settings.json`. Tray menu → *Edit settings…*, then *Reload settings*.

```json
{
  "hotkeys": {
    "area": "Ctrl+Shift+2",
    "fullscreen": "Ctrl+Shift+1",
    "window": "Ctrl+Shift+3",
    "repeat_area": "Ctrl+Shift+4",
    "delayed_fullscreen": "Ctrl+Shift+5"
  },
  "after_capture": { "open_editor": true, "copy_to_clipboard": false, "save_to_folder": false },
  "save_folder": "",
  "esc_copies": true,
  "area_lens": true,
  "wheel_zooms": true,
  "delay_seconds": 3
}
```

Hotkeys accept `Ctrl`, `Shift`, `Alt`, `Win` plus a letter, digit, `F1`–`F24` or a named key such
as `PrintScreen`. An empty string disables one. `save_folder` empty means `Pictures\Screenshots`.

### Command line

A second launch forwards its arguments to the running instance:

```
glint area | screen | window | active-window | repeat | delay | open <file.png> | quit
```

## Building

On Windows, with Rust installed:

```
cargo build --release
```

Cross-compiling from Linux (needs `mingw-w64`):

```
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

The result is `target/.../release/glint.exe`. It depends only on DLLs that ship with Windows 10
and 11.

## Development

The code is split so that nearly everything can be tested without Windows.

- `src/lib.rs` and its modules are platform-independent. The editor (`editor.rs`) and the capture
  overlay (`overlay.rs`) are plain state machines: input events in, pixels out.
- `src/win/` is the Windows shell: tray, hotkeys, screen capture, clipboard, and three thin
  windows that forward input to the core and blit its buffer.

```
cargo test                        # unit tests and editor behaviour tests
cargo run --example frames        # render scripted UI frames to out/*.png (optional arg: scale)
cargo run --example make_icon     # regenerate assets/glint.ico
```

Every push to `main` is tested and built on a Windows runner (`.github/workflows/build.yml`).
Besides publishing the release, each run force-pushes its logs and the built executable to the
`ci-output` branch, so a failed build can be diagnosed with git access alone:

```
git fetch origin ci-output && git show FETCH_HEAD:status.txt
```

To run the Windows build under Wine, build `tools/wine-shim` first (Wine 8 lacks a DLL that
Rust's standard library imports) and start it inside a Wine virtual desktop:

```
tools/wine-shim/build.sh
wine explorer /desktop=glint,1600x900 target/x86_64-pc-windows-gnu/debug/glint.exe
```

## Not built yet

Roughly in the order they are planned:

1. Scrolling capture.
2. Text recognition (OCR) and QR codes, using the recogniser built into Windows.
3. A settings window, so hotkeys and options do not require editing JSON.
4. Opening JPEG and other formats, opening from the clipboard, saving JPEG.
5. Backdrop (padding, gradient, rounded corners, shadow) and image overlay.
6. More annotation styles: filled shapes, curved arrows, text backgrounds, custom colours,
   text-only blur.
7. Capture history (restore previous), drag-out to other apps, upload.

Known limitations: text annotations use a single font with no fallback, so characters missing
from Segoe UI (CJK, emoji) will not render; captures of HDR displays may look washed out.
