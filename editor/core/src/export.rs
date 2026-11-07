//! The state of an audio export while it runs on the song commands' thread (`session.rs`,
//! `Sessions::export`): what the window shows (stage and progress) and its cancel.

use music_model::export::ExportCtl;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// What the export has reached.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Progress {
    /// A short plain label: Waiting, Rendering, Checking, Writing, Done.
    pub stage: String,
    /// The share of the whole export done, 0 to 1.
    pub done: f64,
}

/// One export. The window keeps it to read the progress and to cancel; the commands' thread
/// reports into it.
pub struct ExportRun {
    progress: Mutex<Progress>,
    cancel: AtomicBool,
}

impl ExportRun {
    /// An export that waits for its turn on the commands' thread.
    pub fn new() -> ExportRun {
        ExportRun { progress: Mutex::new(Progress { stage: "Waiting".into(), done: 0.0 }), cancel: AtomicBool::new(false) }
    }

    pub fn progress(&self) -> Progress {
        self.progress.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Ask the export to stop. A queued export ends as soon as its turn comes; a running one at
    /// the next block or file. No file stays under a final name.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

impl Default for ExportRun {
    fn default() -> Self {
        ExportRun::new()
    }
}

/// An export's run as the renderer's `ExportCtl` (the worker holds the run in an `Arc`).
pub struct Ctl<'a>(pub &'a ExportRun);

impl ExportCtl for Ctl<'_> {
    fn progress(&mut self, stage: &str, done: f64) {
        *self.0.progress.lock().unwrap_or_else(|e| e.into_inner()) = Progress { stage: stage.into(), done };
    }

    fn cancelled(&self) -> bool {
        self.0.cancelled()
    }
}
