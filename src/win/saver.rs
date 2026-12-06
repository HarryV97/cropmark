//! Background file saving.
//!
//! Encoding a 4K capture to PNG takes a few hundred milliseconds, which is far too long to hold
//! up the editor opening after every capture. All writes therefore go through one worker thread.
//! A single queue also keeps writes in order: if a capture is auto-saved and then saved again
//! with edits a moment later, the edited version is guaranteed to be the one left on disk.

use cropmark::encode::PngSpeed;
use cropmark::imagefile::{encode, Format};
use cropmark::image::Image;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::thread::JoinHandle;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

pub struct Job {
    pub img: Image,
    /// Every path gets a copy of the same file.
    pub paths: Vec<PathBuf>,
    /// Window to tell when the job finishes (the editor that asked), or 0 for nobody.
    pub reply_to: isize,
    /// Show a confirmation on success. Failures are always reported.
    pub announce: bool,
}

pub struct Done {
    pub paths: Vec<PathBuf>,
    pub errors: Vec<String>,
    pub reply_to: isize,
    pub announce: bool,
}

pub struct Saver {
    tx: Option<Sender<Job>>,
    handle: Option<JoinHandle<()>>,
}

fn write_all(job: &Job) -> Vec<String> {
    // All copies of one save share a name and so an extension; the first decides the format.
    let format = job.paths.first().map_or(Format::Png, |p| Format::for_path(p));
    let bytes = match encode(&job.img, format, PngSpeed::Small) {
        Ok(b) => b,
        Err(e) => return vec![e],
    };
    let mut errors = Vec::new();
    for path in &job.paths {
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // Write beside the target and rename, so a crash or a full disk never leaves a
            // half-written picture under the real name.
            let mut tmp = path.clone().into_os_string();
            tmp.push(".part");
            let tmp = PathBuf::from(tmp);
            std::fs::write(&tmp, &bytes)?;
            std::fs::rename(&tmp, path)
        })();
        if let Err(e) = result {
            errors.push(format!("{}: {e}", path.display()));
        }
    }
    errors
}

impl Saver {
    /// Start the worker. `main` receives `done_msg` with a boxed [`Done`] in LPARAM per job.
    pub fn start(main: HWND, done_msg: u32) -> Saver {
        let (tx, rx) = channel::<Job>();
        let main = main as isize;
        let handle = std::thread::spawn(move || {
            for job in rx {
                let errors = write_all(&job);
                let done = Box::new(Done { paths: job.paths, errors, reply_to: job.reply_to, announce: job.announce });
                let ptr = Box::into_raw(done);
                unsafe {
                    if PostMessageW(main as HWND, done_msg, 0, ptr as isize) == 0 {
                        // The window is gone (we are shutting down); reclaim the box.
                        drop(Box::from_raw(ptr));
                    }
                }
            }
        });
        Saver { tx: Some(tx), handle: Some(handle) }
    }

    pub fn submit(&self, job: Job) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
    }

    /// Finish everything queued and stop. Called on exit so no save is lost.
    pub fn finish(&mut self) {
        self.tx = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
