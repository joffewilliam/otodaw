//! The editor's MCP server (`editor_core::mcp`) with no window: the same tools, instructions,
//! song commands and Rust render the app serves its agent, on one new project.
//!
//! `agent-eval-server <song name>` with `MUSIC_SETTINGS` (a settings file of the run's own) and
//! `MUSIC_CODE` (the code folder) set. It makes the project in the settings' projects folder,
//! opens it, starts the server on a free port and prints one JSON line:
//! `{"url": ..., "token": ..., "song": ...}`. It runs until its stdin closes.
//!
//! What stands in for the window (`Headless` below): the open song is fixed; play, stop, seek,
//! loop and record refuse (no sound device); `levels source=live` has no live engine;
//! `rescan_samples` refuses. Everything else is the app's own code.

use editor_core::mcp::{Host, McpConfig, McpServer, Status};
use editor_core::session::{model_settings, Audio, Sessions};
use editor_core::settings::{settings_file, Settings};
use editor_core::song::Song;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct Headless {
    settings: Settings,
    open: Mutex<Option<PathBuf>>,
}

impl Headless {
    fn song(&self) -> Result<PathBuf, String> {
        self.open.lock().unwrap().clone().ok_or_else(|| "No project is open.".to_string())
    }
}

impl Host for Headless {
    fn songs(&self) -> Vec<String> {
        self.settings.songs().into_iter().map(|(n, _)| n).collect()
    }
    fn open_song(&self, name: &str) -> Result<PathBuf, String> {
        let p = self.settings.songs().into_iter().find(|(n, _)| n == name).map(|(_, p)| p).ok_or_else(|| format!("No song {name}"))?;
        *self.open.lock().unwrap() = Some(p.clone());
        Ok(p)
    }
    fn status(&self) -> Status {
        let Some(p) = self.open.lock().unwrap().clone() else { return Status::default() };
        let Ok(s) = Song::load(&p) else { return Status { error: format!("{} can't be read", p.display()), ..Status::default() } };
        let g = s.grid(48000);
        Status {
            song_name: s.song.name.clone(),
            song_path: Some(p),
            bpm: s.song.bpm,
            key: s.song.key.clone(),
            bars: s.song.bars,
            sections: s.song.sections.iter().map(|x| (x.name.clone(), x.bars)).collect(),
            playing: false,
            pos: 0,
            loop_frames: (0, g.end()),
            sr: 48000,
            grid: Some(g),
            rendering: false,
            error: String::new(),
            opening: None,
        }
    }
    fn settings_now(&self) -> Option<Settings> {
        Some(self.settings.clone())
    }
    fn save_as(&self, name: &str, parent: &Path) -> Result<PathBuf, String> {
        let copy = editor_core::project::save_as(&self.settings, &self.song()?, parent, name)?;
        *self.open.lock().unwrap() = Some(copy.clone());
        Ok(copy)
    }
    fn rename(&self, name: &str) -> Result<PathBuf, String> {
        let new = editor_core::project::rename(&self.settings, &self.song()?, name)?;
        *self.open.lock().unwrap() = Some(new.clone());
        Ok(new)
    }
    fn import_audio(&self, files: Vec<PathBuf>) -> Result<Vec<String>, String> {
        editor_core::project::import_audio(&self.settings, &self.song()?, &files)
    }
    fn open_backup(&self, sessions: &Sessions, name: &str, who: &str) -> Result<(Option<String>, bool), String> {
        tokio::runtime::Handle::current().block_on(editor_core::backups::open_after_version(sessions, &self.song()?, name, 10, who))
    }
    fn restore_version(&self, sessions: &Sessions, hash: &str, who: &str) -> Result<editor_core::versions::Restored, String> {
        tokio::runtime::Handle::current().block_on(editor_core::versions::restore_as(sessions, &self.song()?, hash, who))
    }
}

fn run() -> Result<(), String> {
    let name = std::env::args().nth(1).ok_or("usage: agent-eval-server <song name>")?;
    let settings = Settings::load()?;
    let file = settings_file();
    // done commits through libgit2, as in the app (main.rs)
    editor_core::versions::install();
    let sessions = Arc::new(Sessions::start(model_settings(&settings, &file), Audio::rust(&settings), None)?);
    let song = match settings.songs().into_iter().find(|(n, _)| *n == name) {
        Some((_, p)) => p,
        None => editor_core::project::create(&settings, &settings.projects, &name, None)?,
    };
    sessions.warm(&song);
    let host = Arc::new(Headless { settings: settings.clone(), open: Mutex::new(Some(song.clone())) });
    let mut cfg = McpConfig::new(settings, host, sessions);
    cfg.port = 0;
    let srv = McpServer::start(cfg)?;
    let grant = srv.tokens().issue("claude")?;
    // the tools that work only during an agent turn work for the whole run
    let _turn = srv.turn().enter();
    let line = serde_json::json!({ "url": srv.url(), "token": grant.token(), "song": song.display().to_string() });
    println!("{line}");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut sink = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut sink);
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("agent-eval-server: {e}");
        std::process::exit(1);
    }
}
