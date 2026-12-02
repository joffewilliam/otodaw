//! The editor's MCP server (docs/editor.md, part 8): the music tools for the agent, over
//! Streamable HTTP on 127.0.0.1, behind a bearer token made for each agent session.
//!
//! The chat (ACP) side registers the server in each agent session:
//!
//! ```ignore
//! let mcp = McpServer::start(McpConfig::new(settings, host, sessions))?;
//! mcp.url();                         // "http://127.0.0.1:7391/mcp"
//! let g = mcp.tokens().issue("claude")?;  // one token per session, revoked when `g` drops
//! g.headers();                       // [("Authorization", "Bearer <token>")]: mcpServers headers
//! mcp.inbox();                       // push the user's chat messages while a turn runs
//! ```
//!
//! Tools: `open_song`, `run`, `changes`, `picks`, `status` and `guide` (guide.rs: the index, or
//! one topic of docs/guide). `run`, `changes` and
//! `picks` run the commands in this process through the window's song sessions (session.rs) as
//! `agent:<name>`, the name the token was issued for. A batch still running after `RUN_WAIT`
//! goes on in the background; `status` shows its progress and the rest of its output.
//!
//! The transport tools `play`, `stop`, `seek`, `loop` and `record` move the open editor's
//! playhead (transport.rs): only during an agent turn, only as the settings `[agent] play` and
//! `record` allow, and never over the user's own playback or recording. `levels` reads the
//! measured levels of the live output or the last render (levels.rs). While the user records,
//! every tool except `status` and `guide` refuses.

mod gaps;
pub mod guide;
mod halt;
mod in_batch;
mod inbox;
mod inventory;
pub mod levels;
mod tools;
mod transport;

pub use halt::Halt;
pub use inbox::Inbox;
pub use tools::Direct;
pub use transport::{AgentTransport, RecordPass, Transport, Turn, TurnGuard};

use crate::settings::Settings as AppSettings;
use crate::versions::Restored;

use crate::engine::Engine;
use crate::mixer::BarGrid;
use crate::session::Sessions;
use crate::settings::Settings;
use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The agent a request's token was issued for. The token check puts it in the request's
/// extensions; the tools read it for `--who agent:<name>`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Agent(pub String);

/// Whether a token's session has had the instructions (`tools::instructions`). The token check
/// puts it in the request's extensions. A session of the app's chat gets them with its first
/// prompt and its token is marked (`Grant::told`); any other session gets them with the result
/// of its first tool call. So every agent has them once, by a way its client can't cut short.
#[derive(Clone, Debug, Default)]
pub(crate) struct Told(Arc<std::sync::atomic::AtomicBool>);

impl Told {
    /// Mark the session as having them. True when it had not: the caller then sends them.
    pub(crate) fn take_first(&self) -> bool {
        !self.0.swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn get(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The tokens the server accepts, each bound to an agent name. Cloning gives another handle to
/// the same set. Tokens live only in memory.
#[derive(Clone, Default)]
pub struct Tokens {
    set: Arc<Mutex<Vec<(String, String, Told)>>>,
}

impl Tokens {
    /// A new token for one agent session, bound to `name` (`claude`, `codex`, ...). The token
    /// works until the returned `Grant` is dropped.
    pub fn issue(&self, name: &str) -> Result<Grant, String> {
        let token = new_token()?;
        let name = clean_name(name);
        let told = Told::default();
        self.lock().push((token.clone(), name.clone(), told.clone()));
        Ok(Grant { tokens: self.clone(), token, name, told })
    }

    /// Like `issue`, with a token the caller already has: 64 hex characters, as `issue` makes.
    /// For a server an agent was connected to by hand, so a restart keeps the agent's header.
    pub fn issue_given(&self, name: &str, token: &str) -> Result<Grant, String> {
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("The token must be 64 hex characters.".into());
        }
        let token = token.to_ascii_lowercase();
        let name = clean_name(name);
        let told = Told::default();
        self.lock().push((token.clone(), name.clone(), told.clone()));
        Ok(Grant { tokens: self.clone(), token, name, told })
    }

    /// Stop accepting every token.
    pub fn revoke_all(&self) {
        self.lock().clear();
    }

    /// Number of tokens that work now.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn revoke(&self, token: &str) {
        self.lock().retain(|(t, _, _)| t != token);
    }

    /// The agent `got` was issued for. Compares against every token, each in constant time.
    fn lookup(&self, got: &str) -> Option<(String, Told)> {
        let set = self.lock();
        let mut found = None;
        for (t, name, told) in set.iter() {
            if same(got.as_bytes(), t.as_bytes()) {
                found = Some((name.clone(), told.clone()));
            }
        }
        found
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(String, String, Told)>> {
        self.set.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// One session's token. Dropping it revokes the token.
pub struct Grant {
    tokens: Tokens,
    token: String,
    name: String,
    told: Told,
}

impl Grant {
    /// 64 hex characters.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The agent name `commands.log` shows for this token (`agent:<name>`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The session has the instructions from its prompt: its tool results don't carry them.
    pub fn told(&self) {
        self.told.take_first();
    }

    /// Whether the session has had the instructions, by `told` or with a tool result.
    pub fn is_told(&self) -> bool {
        self.told.get()
    }

    /// The HTTP headers the session needs: `Authorization: Bearer <token>`.
    pub fn headers(&self) -> Vec<(String, String)> {
        vec![("Authorization".into(), format!("Bearer {}", self.token))]
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        self.tokens.revoke(&self.token);
    }
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grant").field("name", &self.name).finish_non_exhaustive()
    }
}

/// `claude` and `codex` as they are; other names lower case, with only letters, digits, `-` and
/// `_`. Empty gives `agent`.
fn clean_name(raw: &str) -> String {
    let raw = raw.to_lowercase();
    let name: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let name = name.trim_matches('-').to_string();
    if name.is_empty() {
        "agent".into()
    } else {
        name
    }
}

/// What the server needs from the editor window. The app implements it on its own state;
/// tests use a stand-in.
pub trait Host: Send + Sync + 'static {
    /// Names of the songs in the song folders.
    fn songs(&self) -> Vec<String>;
    /// Open a song by name, the same as the app's `open_song` command. Returns its file.
    fn open_song(&self, name: &str) -> Result<PathBuf, String>;
    /// What the editor is doing now.
    fn status(&self) -> Status;
    /// What the settings let the agent do with the transport, as the file has it now.
    fn agent_transport(&self) -> AgentTransport {
        AgentTransport::default()
    }
    /// A recording is going (the record panel's take session).
    fn recording(&self) -> bool {
        false
    }
    /// Do one transport action in the editor, the way the page's buttons do.
    fn transport(&self, _action: Transport) -> Result<(), String> {
        Err("This editor has no transport.".into())
    }
    /// The live meters: `{ "outputs": { name: peak }, "master": peak, "lufs": momentary }`, peaks
    /// linear since the last read. None: no live engine.
    fn live_levels(&self) -> Option<serde_json::Value> {
        None
    }

    // The project and library actions the page has and the agent's gap tools (gaps.rs) share. Each
    // runs the page's own handler body; the tool has checked the rules before it calls.

    /// The settings as the file has them now (a change in the settings window applies at once).
    /// None: the ones the server started with.
    fn settings_now(&self) -> Option<AppSettings> {
        None
    }
    /// The settings file the plugin stars are kept in.
    fn settings_file(&self) -> PathBuf {
        crate::settings::settings_file()
    }
    /// The plugin host the presets are read from.
    fn plugins(&self) -> Box<dyn music_model::seams::Plugins> {
        music_model::seams::make_plugins()
    }
    /// Save as: copy the open project to `parent/name` and open the copy. Returns its song file.
    fn save_as(&self, _name: &str, _parent: &Path) -> Result<PathBuf, String> {
        Err(NO_APP.into())
    }
    /// Rename the open project and open it again. Returns its song file.
    fn rename(&self, _name: &str) -> Result<PathBuf, String> {
        Err(NO_APP.into())
    }
    /// Copy audio files into the open project and add them to the song. Returns the sample names.
    fn import_audio(&self, _files: Vec<PathBuf>) -> Result<Vec<String>, String> {
        Err(NO_APP.into())
    }
    /// Open a backup as `who` (`agent:<name>`): a version of the song first. Returns that version
    /// (None: the song matched the last one) and whether the song changed.
    fn open_backup(&self, _sessions: &Sessions, _name: &str, _who: &str) -> Result<(Option<String>, bool), String> {
        Err(NO_APP.into())
    }
    /// Restore a version as `who`.
    fn restore_version(&self, _sessions: &Sessions, _hash: &str, _who: &str) -> Result<Restored, String> {
        Err(NO_APP.into())
    }
    /// Start the sample folder scan.
    fn samples_rescan(&self) -> Result<(), String> {
        Err(NO_APP.into())
    }
    /// Where the sample folder scan is.
    fn samples_scan(&self) -> Scan {
        Scan::Idle
    }
}

const NO_APP: &str = "This editor can't do that.";

/// The sample folder scan.
#[derive(Clone, Debug, PartialEq)]
pub enum Scan {
    /// None has run.
    Idle,
    Running,
    /// The last scan ended; `error` is its last line when it failed.
    Done { ok: bool, error: String },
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
    /// The song's bar lines at `sr` (tempo changes and signatures); None: `bpm` in 4/4.
    pub grid: Option<BarGrid>,
    /// The render worker is rendering a version of the song.
    pub rendering: bool,
    /// The last render or open error, or why there is no engine.
    pub error: String,
    /// A song the editor was asked to open and hasn't opened yet.
    pub opening: Option<PathBuf>,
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
        opening: e.opening.lock().unwrap().clone(),
        ..Status::default()
    };
    if let Some(song) = song {
        st.bpm = song.song.bpm;
        st.key = song.song.key.clone();
        st.bars = song.song.bars;
        st.grid = Some(song.grid(crate::engine::SR));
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
    pub host: Arc<dyn Host>,
    /// The song commands the window uses too (session.rs): `run`, `changes` and `picks` go
    /// through them.
    pub sessions: Arc<Sessions>,
    /// How long `run` and a `levels` render wait for their batch before they return and the
    /// batch goes on in the background. Claude Code gives a tool call 60 seconds, Codex 300.
    pub run_wait: Duration,
}

/// The wait of `run` and of a `levels` render before the batch goes on in the background: under
/// the shortest client limit (Claude Code's 60 seconds), with room for the reply.
pub const RUN_WAIT: Duration = Duration::from_secs(50);

impl McpConfig {
    pub fn new(settings: Settings, host: Arc<dyn Host>, sessions: Arc<Sessions>) -> McpConfig {
        McpConfig { port: settings.mcp_port, settings, host, sessions, run_wait: RUN_WAIT }
    }
}

/// The running server. Dropping it stops the server and revokes every token.
pub struct McpServer {
    port: u16,
    tokens: Tokens,
    inbox: Inbox,
    halt: Halt,
    turn: Turn,
    direct: Direct,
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
        let tokens = Tokens::default();
        let inbox = Inbox::new();
        let halt = Halt::new();
        let turn = Turn::new();
        let cancel = CancellationToken::new();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("mcp-server")
            .enable_all()
            .build()
            .map_err(|e| format!("MCP server: {e}"))?;
        let tools = tools::Tools::new(cfg.host, cfg.settings, cfg.sessions, cfg.run_wait, inbox.clone(), halt.clone(), turn.clone());
        let direct = Direct::new(tools.clone(), "agent");
        let ct = cancel.clone();
        let gate = Arc::new(Gate { tokens: tokens.clone(), hosts: [format!("127.0.0.1:{port}"), format!("localhost:{port}")] });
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
                        .layer(axum::middleware::from_fn_with_state(gate, check_request));
                    let stop = ct.clone();
                    if let Err(e) = axum::serve(listener, app).with_graceful_shutdown(async move { stop.cancelled().await }).await {
                        eprintln!("MCP server: {e}");
                    }
                });
                rt.shutdown_timeout(std::time::Duration::from_secs(2));
            })
            .map_err(|e| format!("MCP server: {e}"))?;
        Ok(McpServer { port, tokens, inbox, halt, turn, direct, cancel, thread: Some(thread) })
    }

    /// The port the server listens on: the set one, or a free one when that was taken.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// `http://127.0.0.1:<port>/mcp`, with the real port.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    /// The tokens the server accepts. `issue` one for each agent session.
    pub fn tokens(&self) -> Tokens {
        self.tokens.clone()
    }

    /// The queue of the user's chat messages that `run` hands to the agent.
    pub fn inbox(&self) -> Inbox {
        self.inbox.clone()
    }

    /// The stop `run` checks before each batch (the spending limit).
    pub fn halt(&self) -> Halt {
        self.halt.clone()
    }

    /// The agent turns that are running. The chat holds `enter()` for each turn: the transport
    /// tools refuse outside one.
    pub fn turn(&self) -> Turn {
        self.turn.clone()
    }

    /// The same tools for the built-in agent, called in this process as `agent:<name>`.
    pub fn direct(&self, name: &str) -> Direct {
        self.direct.named(name)
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.tokens.revoke_all();
        self.cancel.cancel();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What every request must pass before it reaches the MCP service.
struct Gate {
    tokens: Tokens,
    /// `127.0.0.1:<port>` and `localhost:<port>`.
    hosts: [String; 2],
}

/// Refuse requests that don't come from a local agent with a live token:
/// - a `Host` other than `127.0.0.1:<port>` or `localhost:<port>` (DNS rebinding): 403
/// - any `Origin` header (a web page): 403
/// - a missing or unknown bearer token: 401
///
/// A good token puts its agent name in the request's extensions.
async fn check_request(State(gate): State<Arc<Gate>>, mut req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !gate.hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
        return (StatusCode::FORBIDDEN, "Wrong host").into_response();
    }
    if req.headers().contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "Requests from web pages are refused").into_response();
    }
    let got = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
    let name = got.strip_prefix("Bearer ").and_then(|t| gate.tokens.lookup(t));
    match name {
        Some((name, told)) => {
            req.extensions_mut().insert(Agent(name));
            req.extensions_mut().insert(told);
            next.run(req).await
        }
        None => {
            let msg = if got.is_empty() { "Missing token" } else { "Wrong token" };
            (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer realm=\"music-editor\"")], msg).into_response()
        }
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

/// `9:1` for the start of bar 9, `9:2.5` half way through beat 2 (beats are quarter notes: a
/// 4/4 bar has 4, a 7/8 bar 3.5).
pub(crate) fn bar_beat(frame: u64, g: &BarGrid) -> String {
    let beats = g.beats_at(frame);
    let beats = (beats * 100.0).round() / 100.0;
    let (bar, in_bar) = g.bar_of_beats(beats);
    let beat = in_bar + 1.0;
    let beat = (beat * 100.0).round() / 100.0;
    format!("{}:{}", bar + 1, trim_num(beat))
}

fn trim_num(x: f64) -> String {
    let s = format!("{x:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The `status` tool's text.
pub(crate) fn status_text(s: &Status) -> String {
    let mut out = vec![];
    if let Some(p) = &s.opening {
        out.push(format!("opening: {} (the editor is still opening it; the song below is the one before)", crate::project::name_of(p)));
    }
    if s.song_path.is_none() {
        out.push("song: none open (open_song opens one)".to_string());
    } else {
        let key = if s.key.is_empty() { String::new() } else { format!("{}, ", s.key) };
        out.push(format!("song: {} ({key}{} bpm, {} bars)", s.song_name, trim_num(s.bpm), s.bars));
        if s.bpm > 0.0 && s.bars > 0 && s.sr > 0 {
            let g = s.grid.clone().unwrap_or_else(|| BarGrid::new(s.bpm, s.bars, s.sr));
            let at = bar_beat(s.pos.min(g.end()), &g);
            let bar = g.bar_of_beats(g.beats_at(s.pos)).0 as u32 + 1;
            let section = s.sections.iter().find(|(_, b)| b[0] <= bar && bar <= b[1]).map(|(n, _)| format!(" ({n})")).unwrap_or_default();
            out.push(format!("{}: bar {at}{section}", if s.playing { "playing" } else { "stopped" }));
            let (a, b) = s.loop_frames;
            let b = b.min(g.end());
            let on_lines = |f: u64| g.line(g.nearest_bar(f)).abs_diff(f) <= 1;
            let range = if on_lines(a) && on_lines(b) && b > a {
                let first = g.nearest_bar(a) + 1;
                let last = g.nearest_bar(b);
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
pub(crate) mod tests;
