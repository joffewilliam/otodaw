// File > Export audio... (docs/app_shell.md part 3): the commands the export dialog calls. The
// export itself runs on the song commands' thread (editor_core::session::Sessions::export), in
// the same queue as every other song command, with the Rust renderer. This file starts it,
// reports its progress and passes on the cancel.

use crate::App;
use editor_core::export::{ExportRun, Progress};
use editor_core::project::Layout;
use music_model::export::{Dither, ExportError, ExportOptions, ExportSpec, Format, Stems};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::State;

/// The export running now. There is one at a time.
#[derive(Default)]
pub struct Exports {
    current: Mutex<Option<Arc<ExportRun>>>,
}

/// Clears `Exports::current` when the export ends, however it ends.
struct Running<'a>(&'a Exports);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        *self.0.current.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn format_of(s: &str) -> Result<Format, String> {
    match s {
        "wav16" => Ok(Format::Wav16),
        "wav24" => Ok(Format::Wav24),
        "wav32f" => Ok(Format::Wav32f),
        "mp3" => Ok(Format::Mp3),
        "flac" => Ok(Format::Flac),
        "ogg" => Ok(Format::Ogg),
        "midi" => Ok(Format::Midi),
        _ => Err(format!("Unknown format {s}.")),
    }
}

fn dither_of(s: &str) -> Result<Dither, String> {
    match s {
        "off" => Ok(Dither::Off),
        "tpdf" => Ok(Dither::Tpdf),
        _ => Err(format!("Unknown dither {s}.")),
    }
}

fn stems_of(s: &str) -> Result<Stems, String> {
    match s {
        "none" => Ok(Stems::None),
        "outputs" => Ok(Stems::Outputs),
        "tracks" => Ok(Stems::Tracks),
        _ => Err(format!("Unknown stems choice {s}.")),
    }
}

/// The folder an export goes to unless the dialog says otherwise: `renders\export` in the project.
pub fn default_folder(layout: &Layout) -> PathBuf {
    layout.renders.join("export")
}

/// The dialog's starting folder for the open song.
#[tauri::command]
pub fn export_folder(app: State<App>) -> Result<String, String> {
    let song = app.open.lock().unwrap().clone().ok_or("No project is open.")?;
    let s = app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    Ok(default_folder(&Layout::of(&song, &s)).to_string_lossy().into_owned())
}

/// What the progress poll returns while an export runs.
#[tauri::command]
pub fn export_progress(exports: State<Exports>) -> Option<Progress> {
    exports.current.lock().unwrap().as_ref().map(|r| r.progress())
}

/// Stop the running export. The files already moved to their names are complete; none is half
/// written.
#[tauri::command]
pub fn export_cancel(exports: State<Exports>) {
    if let Some(r) = exports.current.lock().unwrap().as_ref() {
        r.cancel();
    }
}

/// Open the folder in Explorer.
#[tauri::command]
pub fn export_show(folder: String) -> Result<(), String> {
    crate::projects::open_target(&folder)
}

/// Run an export of the open song and wait for it. `format` is `wav16`, `wav24`, `wav32f`, `mp3`, `flac`, `ogg` or `midi` (the song's notes; stems are ignored);
/// `stems` is `none`, `outputs` or `tracks`; `first` and `last` are the bars; `folder` is empty
/// for the project's `renders\export`. `rate` (Hz), `dither` (`off` or `tpdf`) and `kbps` are left out for the format's default; one that doesn't fit the format is an error. Returns `{ cancelled: true }`, or the folder, the files,
/// the figures and the problems count. Errors are plain sentences for the dialog.
#[tauri::command]
pub async fn export_audio(
    app: State<'_, App>,
    exports: State<'_, Exports>,
    format: String,
    first: i64,
    last: i64,
    stems: String,
    folder: String,
    rate: Option<u32>,
    dither: Option<String>,
    kbps: Option<u32>,
) -> Result<Value, String> {
    let (format, stems) = (format_of(&format)?, stems_of(&stems)?);
    let options = ExportOptions { rate, dither: dither.as_deref().map(dither_of).transpose()?, kbps };
    let song = app.open.lock().unwrap().clone().ok_or("No project is open.")?;
    let ss = app.sessions.clone().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let dir = if folder.trim().is_empty() {
        let s = app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())?;
        default_folder(&Layout::of(&song, &s))
    } else {
        PathBuf::from(folder.trim())
    };
    let run = Arc::new(ExportRun::new());
    {
        let mut cur = exports.current.lock().unwrap();
        if cur.is_some() {
            return Err("An export is already running.".into());
        }
        *cur = Some(run.clone());
    }
    let _running = Running(&exports);
    let spec = ExportSpec { name: String::new(), format, first, last, stems, dir, options, loop_tail_s: None };
    match ss.export(&song, spec, run).await {
        Ok(r) => Ok(json!({
            "cancelled": false,
            "folder": r.folder,
            "files": r.files,
            "first": r.first,
            "last": r.last,
            "seconds": r.audio_s,
            "took": r.took_s,
            "lufs": r.lufs,
            "truePeak": r.true_peak,
            "problems": r.problems,
            "measureError": r.measure_error,
            // a stem that clips in its file is told in the dialog, not only in the report
            "notes": songrender::seam::export::clip_warnings(&r.lines).into_iter().chain(r.notes).collect::<Vec<_>>(),
            "lines": r.lines,
        })),
        Err(ExportError::Cancelled) => Ok(json!({ "cancelled": true })),
        Err(ExportError::Failed(m)) => Err(m),
    }
}
