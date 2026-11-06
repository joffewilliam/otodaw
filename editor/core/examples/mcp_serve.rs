//! The editor's MCP server without the window, for connecting an agent by hand: the real
//! engine and render worker, no sound card.
//!
//!     cargo run -p music-editor-core --example mcp_serve -- [<settings.toml>] [<port>] [<song>] [<name>]
//!
//! Prints the URL and one token, opens <song> when given, and serves until it is stopped.
//! `commands.log` shows the agent as `agent:<name>` (default `agent`).

use editor_core::engine::Engine;
use editor_core::mcp::{self, Host, McpConfig, McpServer};
use editor_core::settings::{code_folder, settings_file, Settings};
use std::path::PathBuf;
use std::sync::Arc;

struct EngineHost {
    settings: Settings,
    engine: Engine,
}

impl Host for EngineHost {
    fn songs(&self) -> Vec<String> {
        self.settings.songs().into_iter().map(|(n, _)| n).collect()
    }
    fn open_song(&self, name: &str) -> Result<PathBuf, String> {
        let p = self.settings.songs().into_iter().find(|(n, _)| n == name).map(|(_, p)| p).ok_or_else(|| format!("No song {name}"))?;
        self.engine.open(&p);
        Ok(p)
    }
    fn status(&self) -> mcp::Status {
        mcp::status_of(&self.engine)
    }
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let file = args.first().map(PathBuf::from).unwrap_or_else(settings_file);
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
    let host = Arc::new(EngineHost { settings: settings.clone(), engine });
    let log = settings.reports.join("editor").join("commands_audio_mcp_serve.log");
    let (audio, no_sound) = editor_core::session::Audio::python(&settings, &file, &log);
    let sessions = Arc::new(editor_core::session::Sessions::start(editor_core::session::model_settings(&settings, &file), audio, no_sound)?);
    let mut cfg = McpConfig::new(settings, host.clone(), sessions);
    if let Some(p) = args.get(1) {
        cfg.port = p.parse().map_err(|_| format!("not a port: {p}"))?;
    }
    let srv = McpServer::start(cfg)?;
    if let Some(song) = args.get(2) {
        host.open_song(song)?;
    }
    let grant = srv.tokens().issue(args.get(3).map(String::as_str).unwrap_or("agent"))?;
    println!("url {}", srv.url());
    println!("token {}", grant.token());
    loop {
        std::thread::park();
    }
}
