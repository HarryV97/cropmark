# Cropmark

A fast, lightweight screenshot and annotation tool for Windows, written in Rust.

Cropmark lives in the system tray. A hotkey freezes the screen, you drag out a region, and it opens
in an editor where you can annotate, measure and inspect pixels. Every capture is saved
automatically, and `Esc` copies the result and gets out of the way.

- One native executable of about 1.5 MB, with an optional built-in install and no runtime needed.
- No GPU, no web view: everything is drawn in software into plain Win32 windows.
- Per-monitor DPI aware.

The name comes from the corner marks printers use to show where a page will be trimmed, which is
also what the icon shows. Before version 0.3 the app was called Glint; an existing install is
carried over automatically (settings, start with Windows, and the old copy is asked to quit).

## Download

The newest build is the latest release on the repository's **Releases** page
(`https://github.com/HarryV97/cropmark/releases/latest`): one file, `cropmark.exe`. A new build is
published automatically for every push to `main`.

The executable is not code-signed, so the first time you run it Windows shows "Windows protected
your PC". Choose *More info*, then *Run anyway*.

### Installing

`cropmark.exe` runs from wherever you saved it. To make it behave like an installed program,
choose **Install Cropmark…** from its tray menu (or Settings → About → Install). That:

- copies the program to `%LOCALAPPDATA%\Programs\Cropmark`,
- starts it with Windows,
- adds it to the Start menu,
- adds **Edit with Cropmark** to the right-click menu of pictures in Explorer (on Windows 11,
  under *Show more options*) and lists Cropmark under *Open with*, without changing the program
  pictures open in by default, and
- lists it under Windows Settings → Apps, with a working Uninstall.

It needs no administrator rights and writes nothing outside your user profile. Afterwards the
file you downloaded can be deleted. Uninstalling (from Windows Settings → Apps, or Settings →
About → Uninstall) removes all of the above and leaves your settings and screenshots alone.

Without installing, "Start with Windows" in Settings → General does just that one thing for the
copy you are running.

## Status

Version 0.7.1. Capture (including scrolling capture), opening existing pictures, annotate, save,
copy, text recognition, settings, installing and self-updating all work.

How it has been verified: the unit and behaviour tests pass on Linux and on a Windows runner
(including text recognition against the real Windows recogniser), and the Windows executable has
been driven with real mouse and keyboard input under Wine. It has had only brief hands-on use on
a real Windows desktop, so mixed-DPI multi-monitor setups and HDR displays are unverified.

## Using it

Run `cropmark.exe`. An icon appears in the tray; click it for the menu.

### Global shortcuts

| Shortcut       | Action                                       |
| -------------- | -------------------------------------------- |
| `Ctrl+Shift+1` | Capture the screen under the cursor          |
| `Ctrl+Shift+2` | Capture an area                              |
| `Ctrl+Shift+3` | Capture the active window                    |
| `Ctrl+Shift+4` | Repeat the last area                         |
| `Ctrl+Shift+5` | Capture the screen after a delay             |
| `Ctrl+Shift+6` | Copy text from the screen (OCR)              |
| `Ctrl+Shift+7` | Scrolling capture                            |

All of them can be changed in Settings → Shortcuts.

### While selecting an area

| Input              | Action                                             |
| ------------------ | -------------------------------------------------- |
| Drag               | Select a rectangle                                 |
| `Shift` + drag     | Constrain to a square                              |
| `Space` + drag     | Move the rectangle instead of resizing it          |
| `Space`            | Switch to picking a window (and back)              |
| `Enter`            | Capture the whole monitor                          |
| Arrow keys         | Nudge the cursor 1 px (`Shift`: 10 px)             |
| `L`                | Toggle the magnifier                               |
| `Esc`, right-click | Cancel                                             |

### Scrolling capture

`Ctrl+Shift+7`, then drag over the part of a window that scrolls (or press `Space` and click the
window). Cropmark scrolls it for you and joins what goes past into one tall picture, which then
opens in the editor like any other capture. It stops at the end of the page, at the length limit
(20,000 px unless changed in Settings → Capture & editor), or when you press `Esc` or click the
status pill. Whatever was collected up to that point is kept.

- Toolbars and footers that stay put while the page scrolls are kept once, at the top and bottom.
- A scrollbar caught inside the selection is trimmed off.
- Leave the mouse alone while it runs: Cropmark moves the pointer to send the scrolling.
- Start with the page scrolled to where the picture should begin. It only scrolls downwards.

It works by comparing frames, so it needs content that scrolls as a whole. Pages that load more
as you go, or have video or animation in view, may stop early, and content that repeats exactly
(an empty table, say) cannot always be measured correctly.

In the editor a long capture is shown like a document: fitted to the window's width, starting at
the top. The wheel, `Page Up`/`Page Down` and `Home`/`End` scroll it; `Ctrl`+wheel zooms.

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
| `Ctrl+C`                      | Copy (only the selected region if there is one), then close  |
| `Ctrl+S`                      | Save now, under the picture's current name                   |
| Save button                   | Save under a name you type                                   |
| `Ctrl+Shift+S`                | Save anywhere, through the Windows save dialog               |
| `Ctrl+O`                      | Open a picture file                                          |
| `Ctrl+Shift+V`                | Open the picture (or picture file) on the clipboard          |
| `Ctrl+T`                      | Copy the text in the picture (or in the selected region)     |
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

`Ctrl+C` and the Copy button treat copying as the last step: the picture goes to the clipboard
and the editor closes, asking about unsaved edits as usual. Settings → General can make it
minimise instead, or stay open as it did before version 0.6.

Each tool remembers its own colour and thickness. Blur, pixelate, spotlight and crop are
non-destructive: they can be moved, resized, deleted or undone until the image is exported.

Pinned images: drag to move, scroll to resize, right-click for a menu, double-click or `Esc` to
dismiss.

### Opening existing pictures

Pictures you already have, such as downloads or earlier screenshots, open in the same editor:

- right-click a picture in Explorer and choose **Edit with Cropmark** (after installing),
- drag a picture file onto the editor window,
- `Ctrl+O` in the editor, or *Open picture…* in the tray menu (starts in Downloads),
- `Ctrl+Shift+V` in the editor, or *Open from clipboard* in the tray menu, for a picture copied
  in a browser or another program, or a picture file copied in Explorer.

PNG, JPEG, BMP, GIF (first frame), TIFF and ICO always open. WebP and HEIC open where Windows has
the matching image extension installed, as Windows 11 usually does. Phone photos are turned
upright according to the rotation the camera recorded.

Edits to an opened picture are saved **next to it, as a separate copy**: `holiday.jpg` becomes
`holiday edited.jpg`, and the original is never overwritten. JPEG stays JPEG; other kinds are
saved as PNG. To replace the original deliberately, use `Ctrl+Shift+S` and pick it; Windows asks
before overwriting.

If the editor already holds a picture with unsaved edits, opening another one (or taking a new
capture) first asks whether to save them, following the same setting as closing the editor.
*Cancel* keeps the current picture.

### Saving

Every capture is written to the screenshot folder the moment it is taken, named by date and time
(`Cropmark 2026-11-27 14.03.22.png`). The default folder is `Pictures\Screenshots`. In Settings →
Saving you can replace it with one or more folders of your own; a saved picture is written to
every folder in the list.

When you close the editor after changing a picture, Cropmark asks whether to save the edited version
and lets you type a name for it:

- Keep the suggested name and the edited picture replaces the automatically saved original.
- Type a new name and it is saved alongside the original.
- `Esc` again leaves without saving. The edit is still on the clipboard.

Settings → General can change this to always save or never ask. A picture only ever overwrites
files it wrote itself; a name that is already taken by something else gets a number appended.

### Text recognition

`Ctrl+Shift+6`, then drag over any text on screen: the text is copied to the clipboard. In the
editor, `Ctrl+T` or the toolbar button does the same for the picture or the selected region.

Recognition uses the engine built into Windows 10 and 11, with the languages installed on the
machine. Nothing is bundled and nothing leaves the computer. If Windows reports that no
recognition language is installed, add one under Settings → Time & language → Language & region.

### Settings

Tray menu → *Settings…*. Changes apply immediately.

- **General**: what happens after a capture (open the editor, copy, save automatically), what
  `Esc`, `Ctrl+C` and closing do, start with Windows.
- **Saving**: the screenshot folders.
- **Shortcuts**: click a shortcut and press the new keys. A combination that another program
  already holds is flagged.
- **Capture & editor**: magnifier, delay length, mouse-wheel behaviour, line breaks in recognised
  text.
- **About**: version and update check.

Settings are stored in `%APPDATA%\Cropmark\settings.json`.

### Updates

Cropmark looks for a newer build shortly after it starts and once a day after that. When there is
one it shows a notification and adds an *Install update* item to the tray menu. Nothing is
downloaded or installed until you choose that. Settings → About has the switch, a *Check now*
button and the same *Install update* button.

Installing an update:

1. looks up the newest build again, since what an earlier check found may be out of date,
2. downloads that build's program file and checks that it is a Windows program and matches the
   SHA-256 checksum published with it,
3. tries again, up to three times, if the connection drops or a new build appears mid-download,
4. replaces the program file (putting the old one back if that fails) and restarts Cropmark.

If anything goes wrong, or the download takes more than three minutes, nothing is changed and
the update stays on offer. With the editor open, the new version takes effect at the next start
instead of restarting straight away.

Every build has its own release, which never changes once published; the ten newest are kept.
The check reads `version.json` from the latest of them, and that file names the program file of
its own release, so the two always match. `update_url` in `settings.json` can point the check at
a copy hosted elsewhere; that copy must then name the program file (`exe`) and its checksum
(`sha256`).

### Command line

A second launch forwards its arguments to the running instance:

```
cropmark area | screen | window | active-window | scroll | repeat | delay | ocr | settings | open <file.png> | quit
cropmark install | uninstall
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

The result is `target/.../release/cropmark.exe`. It depends only on DLLs that ship with Windows 10
and 11.

## Development

The code is split so that nearly everything can be tested without Windows.

- `src/lib.rs` and its modules are platform-independent. The editor (`editor.rs`), the capture
  overlay (`overlay.rs`) and the settings window (`settings_ui.rs`) are plain state machines:
  input events in, pixels out, plus a list of actions for the shell to carry out.
- `src/win/` is the Windows shell: tray, hotkeys, screen capture, clipboard, background saving,
  the update check, and thin windows that forward input to the core and blit its buffer.
- `src/ocr.rs` is the one Windows-only module in the library, so that it can be tested on CI.

```
cargo test                        # unit and behaviour tests
cargo run --example frames        # render scripted UI frames to out/*.png (optional arg: scale)
cargo run --example make_icon     # regenerate assets/cropmark.ico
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
wine explorer /desktop=cropmark,1600x900 target/x86_64-pc-windows-gnu/debug/cropmark.exe
```

Wine has no text recogniser, so OCR can only be exercised on Windows.

## Not built yet

Roughly in the order they are planned:

1. QR codes.
2. A file-name template.
3. Backdrop (padding, gradient, rounded corners, shadow) and image overlay.
4. More annotation styles: filled shapes, curved arrows, text backgrounds, custom colours,
   text-only blur.
5. Capture history (restore previous), drag-out to other apps, upload.
6. Scrolling capture upwards and sideways.

Known limitations: text annotations use a single font with no fallback, so characters missing
from Segoe UI (CJK, emoji) will not render; captures of HDR displays may look washed out.
