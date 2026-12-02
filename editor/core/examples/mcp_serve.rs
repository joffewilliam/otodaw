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
    let host = Arc::new(EngineHost { settings: settings.clone(), engine });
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
