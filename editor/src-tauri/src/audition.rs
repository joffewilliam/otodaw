// Hear a note clip's sample from the piano roll's keyboard (src/pianoroll/audition.ts). The
// sample is built after its edits by the model's audition seam (music_model SampleBuilder: the
// Rust sample editor), once per sample definition; the page pitches it.
// The editor and its cache live on a dedicated worker thread.

use crate::App;
use music_model::seams::{SampleBuilder, SeamError};
use songrender::edits::{EditConfig, Editor};
use music_model::song::Song;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use tauri::State;

struct Job {
    song: PathBuf,
    sample: String,
    reply: Sender<Result<Vec<u8>, String>>,
}

static JOBS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();

fn jobs(repo: PathBuf, tools: PathBuf, plugins: Vec<PathBuf>) -> Sender<Job> {
    JOBS.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("audition".into())
            .spawn(move || {
                let mut editor = Editor::new(EditConfig::with_tools(&repo, &tools, &plugins));
                let mut cache: HashMap<u64, Vec<u8>> = HashMap::new();
                for j in rx {
                    let _ = j.reply.send(build(&mut editor, &mut cache, &j.song, &j.sample));
                }
            })
            .expect("the audition thread failed to start");
        Mutex::new(tx)
    })
    .lock()
    .unwrap()
    .clone()
}

/// What decides how a sample sounds: its definition, and the whole song when an edit takes
/// sound from other samples or tracks (layer, resample track|group).
fn key_of(song: &Song, path: &Path, name: &str) -> u64 {
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    name.hash(&mut h);
    let base = name.split('.').next().unwrap_or(name);
    match song.samples.get(base) {
        Some(d) => {
            d.from.hash(&mut h);
            d.edits.hash(&mut h);
            let takes_others = |e: &String| {
                let w: Vec<&str> = e.split_whitespace().take(2).collect();
                matches!(w.as_slice(), ["layer", ..] | ["resample", "track" | "group", ..])
            };
            if d.edits.iter().any(takes_others) {
                song.dumps().hash(&mut h);
            }
            // a new recording or a replaced file under the same name
            if let Ok(m) = std::fs::metadata(&d.from).and_then(|m| m.modified()) {
                m.hash(&mut h);
            }
        }
        None => song.dumps().hash(&mut h),
    }
    h.finish()
}

fn seam(e: SeamError) -> String {
    match e {
        SeamError::User(m) | SeamError::Internal(m) => m,
    }
}

/// The sample's root note (8 bytes, little-endian f64; NaN: no pitch) and then its WAV.
fn build(b: &mut dyn SampleBuilder, cache: &mut HashMap<u64, Vec<u8>>, path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let song = Song::load(path)?;
    let key = key_of(&song, path, name);
    if let Some(v) = cache.get(&key) {
        return Ok(v.clone());
    }
    let root = b.root_midi(&song, name).map_err(seam)?;
    let wav = std::env::temp_dir().join(format!("music_editor_audition_{}_{key:016x}.wav", std::process::id()));
    b.write_wav(&song, name, &wav).map_err(seam)?;
    let bytes = std::fs::read(&wav).map_err(|e| format!("{}: {e}", wav.display()));
    let _ = std::fs::remove_file(&wav);
    let mut out = root.unwrap_or(f64::NAN).to_le_bytes().to_vec();
    out.extend(bytes?);
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(key, out.clone());
    Ok(out)
}

/// The open song's sample `sample`, built for the keyboard: root note then WAV (see build).
#[tauri::command]
pub async fn audition_sample(app: State<'_, App>, sample: String) -> Result<tauri::ipc::Response, String> {
    let s = app.settings.clone().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let song = app.open.lock().unwrap().clone().ok_or("No project is open.")?;
    let (tx, rx) = channel();
    jobs(s.code.clone(), s.tools.clone(), s.plugin_folders.clone())
        .send(Job { song, sample, reply: tx })
        .map_err(|_| "The audition thread stopped".to_string())?;
    let r = tauri::async_runtime::spawn_blocking(move || rx.recv()).await.map_err(|e| e.to_string())?;
    let bytes = r.map_err(|_| "The audition thread stopped".to_string())??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// True when MUSIC_EDITOR_MUTE is set. The page's own Web Audio (the sample previews) connects
/// to nothing then, as the Rust output plays nothing.
#[tauri::command]
pub fn audio_muted() -> bool {
    crate::audio::muted()
}

/// Play (`on`) or let go of `key` (MIDI 0-127) at `velocity` (1-127) on the instrument of
/// `track` in the live engine: a built-in instrument or a hosted plugin. False when the track
/// has no instrument playing there.
#[tauri::command]
pub fn audition_key(app: State<App>, track: String, key: u8, velocity: u8, on: bool) -> bool {
    match &app.engine {
        Some(e) => e.play_key(&track, key, velocity.min(127) as f32 / 127.0, on),
        None => false,
    }
}
