//! The editor's MCP server without the window, for connecting an agent by hand: the real
//! engine and the same render path as the editor (`Audio::rust`), no sound card.
//!
//!     cargo run -p music-editor-core --example mcp_serve -- [<settings.toml>] [<port>] [<song>] [<name>]
//!
//! Prints the URL and one token, opens <song> when given, and serves until it is stopped.
//! `commands.log` shows the agent as `agent:<name>` (default `agent`). An empty argument or `-`
//! keeps that argument's default.
//!
//! - `MUSIC_MCP_TOKEN` (64 hex characters) makes that the token instead of a new one, so a
//!   restarted server takes the agent's saved header again.
//! - An agent connected by hand has no chat turns, so one turn is held for as long as the server
//!   runs: the tools that change the project (`save_file`, the transport) work at any time.
//! - The project tools work as in the app: `save_as`, `rename_project`, `import_audio`,
//!   `open_backup`, `restore_version` and `rescan_samples`.

use editor_core::engine::Engine;
use editor_core::mcp::{self, Host, McpConfig, McpServer, Scan};
use editor_core::project;
use editor_core::session::Sessions;
use editor_core::settings::{code_folder, settings_file, Settings};
use editor_core::versions::Restored;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct EngineHost {
    settings: Settings,
    /// The settings file, read again for each call that needs the settings as they are now.
    file: PathBuf,
    engine: Engine,
    /// The sample folder scan: running, and the last one's end.
    scanning: Arc<AtomicBool>,
    last_scan: Arc<Mutex<Option<(bool, String)>>>,
}

impl EngineHost {
    fn open_path(&self) -> Result<PathBuf, String> {
        mcp::status_of(&self.engine).song_path.ok_or_else(|| "No song is open.".to_string())
    }
    fn settings_now_or_start(&self) -> Settings {
        Settings::load_from(&self.file, &code_folder()).unwrap_or_else(|_| self.settings.clone())
    }
    /// Open `song` and wait until the engine shows it, as the app's open does. The engine opens
    /// it after what it is doing, which a song with many plugins can make long.
    fn open_and_wait(&self, song: &Path) -> Result<(), String> {
        self.engine.open(song);
        let end = std::time::Instant::now() + Duration::from_secs(180);
        loop {
            let st = mcp::status_of(&self.engine);
            if st.opening.as_deref() != Some(song) {
                return if st.song_path.as_deref() == Some(song) {
                    Ok(())
                } else {
                    Err(format!("The editor did not open {}: {}", song.display(), st.error))
                };
            }
            if std::time::Instant::now() >= end {
                return Err(format!("The editor is still opening {} after 3 minutes.", song.display()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Host for EngineHost {
    fn songs(&self) -> Vec<String> {
        self.settings_now_or_start().songs().into_iter().map(|(n, _)| n).collect()
    }
    fn open_song(&self, name: &str) -> Result<PathBuf, String> {
        let p = self.settings_now_or_start().songs().into_iter().find(|(n, _)| n == name).map(|(_, p)| p).ok_or_else(|| format!("No song {name}"))?;
        self.engine.open(&p);
        Ok(p)
    }
    fn status(&self) -> mcp::Status {
        mcp::status_of(&self.engine)
    }
    fn settings_now(&self) -> Option<Settings> {
        Settings::load_from(&self.file, &code_folder()).ok()
    }
    fn settings_file(&self) -> PathBuf {
        self.file.clone()
    }
    fn save_as(&self, name: &str, parent: &Path) -> Result<PathBuf, String> {
        let song = self.open_path()?;
        let copy = project::save_as(&self.settings_now_or_start(), &song, parent, name)?;
        self.open_and_wait(&copy)?;
        Ok(copy)
    }
    fn rename(&self, name: &str) -> Result<PathBuf, String> {
        let song = self.open_path()?;
        // the player lets go of the song while its folder and files are renamed
        self.engine.close();
        match project::rename(&self.settings_now_or_start(), &song, name) {
            Ok(new_song) => {
                self.open_and_wait(&new_song)?;
                Ok(new_song)
            }
            Err(e) => {
                self.engine.open(&song);
                Err(e)
            }
        }
    }
    fn import_audio(&self, files: Vec<PathBuf>) -> Result<Vec<String>, String> {
        project::import_audio(&self.settings_now_or_start(), &self.open_path()?, &files)
    }
    fn open_backup(&self, sessions: &Sessions, name: &str, who: &str) -> Result<(Option<String>, bool), String> {
        let song = self.open_path()?;
        let keep = self.settings_now_or_start().versions.backups;
        tokio::runtime::Handle::current().block_on(editor_core::backups::open_after_version(sessions, &song, name, keep, who))
    }
    fn restore_version(&self, sessions: &Sessions, hash: &str, who: &str) -> Result<Restored, String> {
        let song = self.open_path()?;
        tokio::runtime::Handle::current().block_on(editor_core::versions::restore_as(sessions, &song, hash, who))
    }
    fn samples_rescan(&self) -> Result<(), String> {
        if self.scanning.swap(true, Ordering::SeqCst) {
            return Err("A scan is running.".into());
        }
        *self.last_scan.lock().unwrap() = None;
        let (s, scanning, last) = (self.settings_now_or_start(), self.scanning.clone(), self.last_scan.clone());
        let scan = move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| editor_core::samples_scan::run(&s, &|_| {})))
                .unwrap_or_else(|_| Err("The scan failed.".to_string()));
            // the sessions' library reads the index again when the file changes
            *last.lock().unwrap() = Some(match result {
                Ok(_) => (true, String::new()),
                Err(e) => (false, e),
            });
            scanning.store(false, Ordering::SeqCst);
        };
        if let Err(e) = std::thread::Builder::new().name("samples-scan".into()).spawn(scan) {
            self.scanning.store(false, Ordering::SeqCst);
            return Err(format!("The scan could not start: {e}"));
        }
        Ok(())
    }
    fn samples_scan(&self) -> Scan {
        if self.scanning.load(Ordering::SeqCst) {
            return Scan::Running;
        }
        match self.last_scan.lock().unwrap().clone() {
            Some((ok, error)) => Scan::Done { ok, error },
            None => Scan::Idle,
        }
    }
}

/// Argument `i`, or None when it is missing, empty or `-`.
fn arg(args: &[String], i: usize) -> Option<&str> {
    args.get(i).map(String::as_str).filter(|a| !a.is_empty() && *a != "-")
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let file = arg(&args, 0).map(PathBuf::from).unwrap_or_else(settings_file);
    let settings = Settings::load_from(&file, &code_folder())?;
    let (engine, mut port) = Engine::start(settings.clone(), None)?;
    // keep the mixer turning so the engine sees a player, as the sound device would
    std::thread::spawn(move || {
        let mut buf = vec![0f32; 2 * 480];
        loop {
            port.process(&mut buf);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
    let host = Arc::new(EngineHost { settings: settings.clone(), file: file.clone(), engine, scanning: Default::default(), last_scan: Default::default() });
    // done and pick commit through libgit2, as in the editor
    editor_core::versions::install();
    let audio = editor_core::session::Audio::rust(&settings);
    let sessions = Arc::new(editor_core::session::Sessions::start(editor_core::session::model_settings(&settings, &file), audio, None)?);
    let mut cfg = McpConfig::new(settings, host.clone(), sessions);
    if let Some(p) = arg(&args, 1) {
        cfg.port = p.parse().map_err(|_| format!("not a port: {p}"))?;
    }
    let srv = McpServer::start(cfg)?;
    if let Some(song) = arg(&args, 2) {
        host.open_song(song)?;
    }
    let name = arg(&args, 3).unwrap_or("agent");
    let grant = match std::env::var("MUSIC_MCP_TOKEN").ok().filter(|t| !t.is_empty()) {
        Some(t) => srv.tokens().issue_given(name, &t)?,
        None => srv.tokens().issue(name)?,
    };
    let _turn = srv.turn().enter();
    println!("url {}", srv.url());
    println!("token {}", grant.token());
    loop {
        std::thread::park();
    }
}
