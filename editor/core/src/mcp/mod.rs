//! The editor's MCP server (docs/editor.md, part 8): the music tools for the agent, over
//! Streamable HTTP on 127.0.0.1, behind a bearer token made for each app run.
//!
//! The chat (ACP) side registers the server in each agent session:
//!
//! ```ignore
//! let mcp = McpServer::start(McpConfig::new(settings, settings_file(), host))?;
//! mcp.url();       // "http://127.0.0.1:7391/mcp"
//! mcp.headers();   // [("Authorization", "Bearer <token>")]: the session's mcpServers headers
//! mcp.inbox();     // push the user's chat messages while a turn runs
//! ```
//!
//! Tools: `open_song`, `run`, `changes`, `picks`, `status` and `guide`. `run`, `changes` and
//! `picks` run `tools/music/daw/daw.py` with `--who agent:<name>`, the same as the shell does.

mod inbox;
mod tools;

pub use inbox::Inbox;

use crate::engine::Engine;
use crate::mixer::BarGrid;
use crate::settings::Settings;
use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Header the chat side may set to name the agent in `commands.log` (`agent:<name>`). Without
/// it, the name comes from the MCP client: `claude` for Claude Code, `codex` for Codex.
pub const AGENT_HEADER: &str = "X-Agent-Name";

/// What the server needs from the editor window. The app implements it on its own state;
/// tests use a stand-in.
pub trait Host: Send + Sync + 'static {
    /// Names of the songs in the song folders.
    fn songs(&self) -> Vec<String>;
    /// Open a song by name, the same as the app's `open_song` command. Returns its file.
    fn open_song(&self, name: &str) -> Result<PathBuf, String>;
    /// What the editor is doing now.
    fn status(&self) -> Status;
}

/// The editor's state for the `status` tool and for finding the open song.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub song_name: String,
    /// The open song's file (None: no song open).
    pub song_path: Option<PathBuf>,
    pub bpm: f64,
    pub key: String,
    pub bars: u32,
    pub sections: Vec<(String, [u32; 2])>,
    pub playing: bool,
    /// Play position and loop, in frames at `sr`.
    pub pos: u64,
    pub loop_frames: (u64, u64),
    pub sr: u32,
    /// The render worker is rendering a version of the song.
    pub rendering: bool,
    /// The last render or open error, or why there is no engine.
    pub error: String,
}

/// The status of a running engine.
pub fn status_of(e: &Engine) -> Status {
    let v = e.view();
    let song = e.song.lock().unwrap().clone();
    let s = &e.shared;
    let mut st = Status {
        song_name: v.song_name.clone(),
        song_path: (!v.song_path.is_empty()).then(|| PathBuf::from(&v.song_path)),
        playing: s.playing.load(Ordering::Relaxed),
        pos: s.pos.load(Ordering::Relaxed),
        loop_frames: (s.loop_a.load(Ordering::Relaxed), s.loop_b.load(Ordering::Relaxed)),
        sr: crate::engine::SR,
        rendering: v.rendering,
        error: v.error.clone(),
        ..Status::default()
    };
    if let Some(song) = song {
        st.bpm = song.song.bpm;
        st.key = song.song.key.clone();
        st.bars = song.song.bars;
        st.sections = song.song.sections.iter().map(|x| (x.name.clone(), x.bars)).collect();
    }
    st
}

/// Server settings.
pub struct McpConfig {
    /// Port on 127.0.0.1; 0 picks a free one. When the port is taken, the server takes a free
    /// one and says so on stderr: agents started by the app get the real URL from the server.
    pub port: u16,
    pub settings: Settings,
    /// The settings file the Python tools read (passed to them as MUSIC_SETTINGS).
    pub settings_file: PathBuf,
    pub host: Arc<dyn Host>,
}

impl McpConfig {
    pub fn new(settings: Settings, settings_file: PathBuf, host: Arc<dyn Host>) -> McpConfig {
        McpConfig { port: settings.mcp_port, settings, settings_file, host }
    }
}

/// The running server. Dropping it stops the server.
pub struct McpServer {
    port: u16,
    token: String,
    inbox: Inbox,
    cancel: CancellationToken,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl McpServer {
    /// Bind 127.0.0.1:<port> and serve `/mcp` on a thread of its own.
    pub fn start(cfg: McpConfig) -> Result<McpServer, String> {
        let listener = match std::net::TcpListener::bind(("127.0.0.1", cfg.port)) {
            Ok(l) => l,
            Err(e) if cfg.port != 0 && e.kind() == std::io::ErrorKind::AddrInUse => {
                let l = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("MCP server: {e}"))?;
                eprintln!("MCP server: port {} is taken; using {}", cfg.port, l.local_addr().map(|a| a.port()).unwrap_or(0));
                l
            }
            Err(e) => return Err(format!("MCP server on port {}: {e}", cfg.port)),
        };
        listener.set_nonblocking(true).map_err(|e| format!("MCP server: {e}"))?;
        let port = listener.local_addr().map_err(|e| format!("MCP server: {e}"))?.port();
        let token = new_token()?;
        let inbox = Inbox::new();
        let cancel = CancellationToken::new();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("mcp-server")
            .enable_all()
            .build()
            .map_err(|e| format!("MCP server: {e}"))?;
        let tools = tools::Tools::new(cfg.host, cfg.settings, cfg.settings_file, inbox.clone());
        let ct = cancel.clone();
        let auth: Arc<str> = format!("Bearer {token}").into();
        let thread = std::thread::Builder::new()
            .name("mcp-server".into())
            .spawn(move || {
                rt.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => l,
                        Err(e) => return eprintln!("MCP server: {e}"),
                    };
                    let config = StreamableHttpServerConfig::default()
                        .with_cancellation_token(ct.child_token())
                        .enforce_origin_validation();
                    let service: StreamableHttpService<tools::Tools, LocalSessionManager> =
                        StreamableHttpService::new(move || Ok(tools.clone()), Default::default(), config);
                    let app = axum::Router::new()
                        .nest_service("/mcp", service)
                        .layer(axum::middleware::from_fn_with_state(auth, check_token));
                    let stop = ct.clone();
                    if let Err(e) = axum::serve(listener, app).with_graceful_shutdown(async move { stop.cancelled().await }).await {
                        eprintln!("MCP server: {e}");
                    }
                });
                rt.shutdown_timeout(std::time::Duration::from_secs(2));
            })
            .map_err(|e| format!("MCP server: {e}"))?;
        Ok(McpServer { port, token, inbox, cancel, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// `http://127.0.0.1:<port>/mcp`
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    /// The bearer token for this app run (64 hex characters). It lives only in memory.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The HTTP headers an agent session needs: `Authorization: Bearer <token>`.
    pub fn headers(&self) -> Vec<(String, String)> {
        vec![("Authorization".into(), format!("Bearer {}", self.token))]
    }

    /// The queue of the user's chat messages that `run` hands to the agent.
    pub fn inbox(&self) -> Inbox {
        self.inbox.clone()
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

async fn check_token(State(auth): State<Arc<str>>, req: Request, next: Next) -> Response {
    let got = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
    if same(got.as_bytes(), auth.as_bytes()) {
        next.run(req).await
    } else {
        let msg = if got.is_empty() { "Missing token" } else { "Wrong token" };
        (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer realm=\"music-editor\"")], msg).into_response()
    }
}

/// Compare without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

fn new_token() -> Result<String, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("MCP server token: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// `9:1` for the start of bar 9, `9:2.5` half way through beat 2 (4 beats a bar).
pub(crate) fn bar_beat(frame: u64, g: &BarGrid) -> String {
    let beats = frame as f64 / (g.bar_frames / 4.0);
    let beats = (beats * 100.0).round() / 100.0;
    let bar = (beats / 4.0).floor();
    let beat = beats - bar * 4.0 + 1.0;
    let beat = (beat * 100.0).round() / 100.0;
    format!("{}:{}", bar as u64 + 1, trim_num(beat))
}

fn trim_num(x: f64) -> String {
    let s = format!("{x:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The `status` tool's text.
pub(crate) fn status_text(s: &Status) -> String {
    let mut out = vec![];
    if s.song_path.is_none() {
        out.push("song: none open (open_song opens one)".to_string());
    } else {
        let key = if s.key.is_empty() { String::new() } else { format!("{}, ", s.key) };
        out.push(format!("song: {} ({key}{} bpm, {} bars)", s.song_name, trim_num(s.bpm), s.bars));
        if s.bpm > 0.0 && s.bars > 0 && s.sr > 0 {
            let g = BarGrid::new(s.bpm, s.bars, s.sr);
            let at = bar_beat(s.pos.min(g.end()), &g);
            let bar = (s.pos as f64 / g.bar_frames).floor() as u32 + 1;
            let section = s.sections.iter().find(|(_, b)| b[0] <= bar && bar <= b[1]).map(|(n, _)| format!(" ({n})")).unwrap_or_default();
            out.push(format!("{}: bar {at}{section}", if s.playing { "playing" } else { "stopped" }));
            let (a, b) = s.loop_frames;
            let b = b.min(g.end());
            let on_lines = |f: u64| g.line((f as f64 / g.bar_frames).round() as u64).abs_diff(f) <= 1;
            let range = if on_lines(a) && on_lines(b) && b > a {
                let first = (a as f64 / g.bar_frames).round() as u64 + 1;
                let last = (b as f64 / g.bar_frames).round() as u64;
                if first == last { format!("bar {first}") } else { format!("bars {first}-{last}") }
            } else {
                format!("{} to {}", bar_beat(a, &g), bar_beat(b, &g))
            };
            let whole = a == 0 && b >= g.end();
            out.push(format!("loop: {range}{}", if whole { " (the whole song)" } else { "" }));
        }
    }
    out.push(format!("render worker: {}", if s.rendering { "busy" } else { "idle" }));
    if !s.error.is_empty() {
        out.push(format!("error: {}", s.error));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests;
