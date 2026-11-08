//! The MCP server over real HTTP on a free port, with the song sessions on a scratch copy of a song.
//! Needs the tools folder's venv Python (the sound bridge the editor uses).

use super::*;
use crate::settings::{settings_file, Settings};
use crate::song::Song;
use rmcp::model::{CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig};
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::Mutex;

pub(crate) const SONG: &str = "mcp_scratch";

fn code() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn toml_path(p: &Path) -> String {
    format!("\"{}\"", p.display().to_string().replace('\\', "/"))
}

/// A folder with its own settings file, song folder and reports, and a copy of a test song.
pub(crate) struct Scratch {
    pub(crate) dir: PathBuf,
    pub(crate) settings: Settings,
    pub(crate) file: PathBuf,
}

impl Scratch {
    pub(crate) fn new(tag: &str) -> Scratch {
        let s = Scratch::without_python_check(tag);
        assert!(s.settings.python().exists(), "no Python at {}", s.settings.python().display());
        s
    }

    fn without_python_check(tag: &str) -> Scratch {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("music_mcp_{}_{tag}_{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("songs")).unwrap();
        let code = code();
        let real = Settings::load_from(&settings_file(), &code).unwrap();
        let file = dir.join("settings.toml");
        std::fs::write(
            &file,
            format!(
                "tools = {}\nprojects = {}\nsong_folders = [{}]\nreports = {}\n",
                toml_path(&real.tools),
                toml_path(&dir.join("projects")),
                toml_path(&dir.join("songs")),
                toml_path(&dir.join("reports"))
            ),
        )
        .unwrap();
        let src = code.join("tools/music/songs/daw_test_riddim.song.toml");
        let text = std::fs::read_to_string(src).unwrap().replacen("name = \"daw_test_riddim\"", &format!("name = \"{SONG}\""), 1);
        std::fs::write(dir.join("songs").join(format!("{SONG}.song.toml")), text).unwrap();
        let settings = Settings::load_from(&file, &code).unwrap();
        Scratch { dir, settings, file }
    }

    pub(crate) fn log(&self) -> Vec<Vec<String>> {
        let f = self.dir.join("reports").join(SONG).join("commands.log");
        std::fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .map(|l| l.split('\t').map(String::from).collect())
            .collect()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The editor as the server sees it: a song that is open, and nothing playing.
pub(crate) struct FakeHost {
    settings: Settings,
    open: Mutex<Option<PathBuf>>,
}

impl Host for FakeHost {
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
        let s = Song::load(&p).unwrap();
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
            grid: Some(g.clone()),
            rendering: false,
            error: String::new(),
        }
    }
}

/// The song sessions the window would share with the server, with the real Python bridge.
fn sessions(s: &Scratch) -> Arc<Sessions> {
    let (make, none) = crate::session::Audio::python(&s.settings, &s.file, &s.dir.join("bridge.log"));
    Arc::new(Sessions::start(crate::session::model_settings(&s.settings, &s.file), make, none).unwrap())
}

pub(crate) fn start(s: &Scratch) -> (McpServer, Arc<FakeHost>) {
    start_with(s, sessions(s), RUN_WAIT)
}

fn start_with(s: &Scratch, sessions: Arc<Sessions>, run_wait: std::time::Duration) -> (McpServer, Arc<FakeHost>) {
    let host = Arc::new(FakeHost { settings: s.settings.clone(), open: Mutex::new(None) });
    let mut cfg = McpConfig::new(s.settings.clone(), host.clone(), sessions);
    cfg.port = 0;
    cfg.run_wait = run_wait;
    (McpServer::start(cfg).unwrap(), host)
}

type Client = RunningService<RoleClient, ClientConfig>;

async fn connect(srv: &McpServer, g: &Grant, client_name: &str, headers: &[(&'static str, &str)]) -> Client {
    let mut h = HashMap::new();
    for (k, v) in headers {
        h.insert(http::HeaderName::from_static(k), http::HeaderValue::from_str(v).unwrap());
    }
    let t = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(srv.url()).auth_header(g.token()).custom_headers(h),
    );
    ClientConfig::new(ClientCapabilities::default(), rmcp::model::Implementation::new(client_name, "1.0"))
        .serve(t)
        .await
        .expect("connect")
}

/// A client for the tests that need no particular agent name.
async fn connect_as(srv: &McpServer, name: &str) -> (Client, Grant) {
    let g = srv.tokens().issue(name).unwrap();
    (connect(srv, &g, "claude-code", &[]).await, g)
}

fn text_of(r: &CallToolResult) -> String {
    let v = serde_json::to_value(&r.content).unwrap();
    v.as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

async fn call(c: &Client, tool: &str, args: Value) -> (String, bool) {
    let mut p = CallToolRequestParams::new(tool.to_string());
    if let Value::Object(m) = args {
        p = p.with_arguments(m);
    }
    let r = c.call_tool(p).await.unwrap_or_else(|e| panic!("{tool}: {e}"));
    (text_of(&r), r.is_error == Some(true))
}

const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;

/// POST an MCP initialize with the given headers. Returns the HTTP status.
async fn post_init_with(url: &str, headers: &[(&str, &str)]) -> u16 {
    let mut r = reqwest::Client::new()
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(INIT);
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    r.send().await.unwrap().status().as_u16()
}

async fn post_init(url: &str, auth: Option<&str>) -> u16 {
    match auth {
        Some(a) => post_init_with(url, &[("Authorization", a)]).await,
        None => post_init_with(url, &[]).await,
    }
}

fn bearer(g: &Grant) -> String {
    format!("Bearer {}", g.token())
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_or_wrong_token_is_refused() {
    let s = Scratch::new("token");
    let (srv, _) = start(&s);
    let g = srv.tokens().issue("claude").unwrap();
    assert_eq!(g.token().len(), 64);
    assert_eq!(post_init(&srv.url(), None).await, 401);
    assert_eq!(post_init(&srv.url(), Some("Bearer nope")).await, 401);
    let wrong: String = g.token().chars().rev().collect();
    assert_eq!(post_init(&srv.url(), Some(&format!("Bearer {wrong}"))).await, 401);
    assert_eq!(post_init(&srv.url(), Some(g.token())).await, 401, "the token without Bearer");
    assert_eq!(post_init(&srv.url(), Some(&bearer(&g))).await, 200);
    // another server (another app run) doesn't know this token
    let (other, _) = start(&s);
    assert_eq!(post_init(&other.url(), Some(&bearer(&g))).await, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_session_gets_its_own_token_until_revoked() {
    let s = Scratch::new("revoke");
    let (srv, _) = start(&s);
    let tokens = srv.tokens();
    assert!(tokens.is_empty(), "no token works before a session asks for one");
    let a = tokens.issue("claude").unwrap();
    let b = tokens.issue("claude").unwrap();
    assert_ne!(a.token(), b.token());
    assert_eq!(tokens.len(), 2);
    assert_eq!(post_init(&srv.url(), Some(&bearer(&a))).await, 200);
    assert_eq!(post_init(&srv.url(), Some(&bearer(&b))).await, 200);
    // the session ends: its token stops working, the other session's keeps working
    let a_auth = bearer(&a);
    drop(a);
    assert_eq!(post_init(&srv.url(), Some(&a_auth)).await, 401);
    assert_eq!(post_init(&srv.url(), Some(&bearer(&b))).await, 200);
    // a client already connected with a revoked token is refused on its next call
    let c = tokens.issue("codex").unwrap();
    let client = connect(&srv, &c, "codex-mcp-client", &[]).await;
    call(&client, "status", json!({})).await;
    drop(c);
    let mut p = CallToolRequestParams::new("status");
    p = p.with_arguments(serde_json::Map::new());
    assert!(client.call_tool(p).await.is_err(), "a revoked token still worked");
    // the app closes (or the agent stops): every token goes
    tokens.revoke_all();
    assert_eq!(post_init(&srv.url(), Some(&bearer(&b))).await, 401);
    let _live = tokens.issue("claude").unwrap();
    assert_eq!(tokens.len(), 1);
    drop(srv);
    assert!(tokens.is_empty(), "stopping the server revokes every token");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_host_or_any_origin_is_refused() {
    let s = Scratch::new("host");
    let (srv, _) = start(&s);
    let g = srv.tokens().issue("claude").unwrap();
    let auth = bearer(&g);
    let port = srv.port();
    let url = srv.url();
    let with_host = |h: String| {
        let (url, auth) = (url.clone(), auth.clone());
        async move { post_init_with(&url, &[("Authorization", &auth), ("Host", &h)]).await }
    };
    assert_eq!(with_host(format!("127.0.0.1:{port}")).await, 200);
    assert_eq!(with_host(format!("localhost:{port}")).await, 200);
    assert_eq!(with_host(format!("LOCALHOST:{port}")).await, 200);
    // DNS rebinding: a page on evil.example has its name point at 127.0.0.1
    assert_eq!(with_host(format!("evil.example:{port}")).await, 403);
    assert_eq!(with_host("127.0.0.1".into()).await, 403, "no port");
    assert_eq!(with_host(format!("127.0.0.1:{}", port.wrapping_add(1))).await, 403);
    // any browser Origin, even our own address, even with a good token
    for origin in [format!("http://127.0.0.1:{port}"), "http://localhost".into(), "https://evil.example".into(), "null".into()] {
        assert_eq!(post_init_with(&url, &[("Authorization", &auth), ("Origin", &origin)]).await, 403, "{origin}");
    }
    // the host check comes before the token check
    assert_eq!(post_init_with(&url, &[("Host", "evil.example")]).await, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_port_gives_a_free_one() {
    let s = Scratch::new("port");
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let host = Arc::new(FakeHost { settings: s.settings.clone(), open: Mutex::new(None) });
    let mut cfg = McpConfig::new(s.settings.clone(), host, sessions(&s));
    cfg.port = port;
    let srv = McpServer::start(cfg).unwrap();
    assert_ne!(srv.port(), port);
    assert_eq!(srv.url(), format!("http://127.0.0.1:{}/mcp", srv.port()));
    // sessions get this URL, and it answers (the Host check uses the real port too)
    let g = srv.tokens().issue("claude").unwrap();
    assert_eq!(post_init(&srv.url(), Some(&bearer(&g))).await, 200);
    drop(taken);
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_the_tools_with_instructions() {
    let s = Scratch::new("list");
    let (srv, _) = start(&s);
    assert!(srv.url().starts_with("http://127.0.0.1:") && srv.url().ends_with("/mcp"));
    let (c, _g) = connect_as(&srv, "claude").await;
    let info = c.peer_info().unwrap();
    assert_eq!(info.server_info.as_ref().unwrap().name, "music-editor");
    assert!(info.instructions.as_deref().unwrap().contains("Call guide once"));
    let tools = c.list_all_tools().await.unwrap();
    let mut names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(names, ["changes", "guide", "open_song", "picks", "run", "status"]);
    // Codex's `auto` approval mode asks before a tool unless it is read-only, or neither
    // destructive nor open-world (codex-rs core/src/mcp_tool_call.rs, requires_mcp_tool_approval)
    for t in &tools {
        let a = t.annotations.as_ref().unwrap_or_else(|| panic!("{} has no annotations", t.name));
        let asks = a.destructive_hint == Some(true)
            || (!a.read_only_hint.unwrap_or(false) && (a.destructive_hint.unwrap_or(true) || a.open_world_hint.unwrap_or(true)));
        assert!(!asks, "Codex would ask before {}", t.name);
    }
    let (g, err) = call(&c, "guide", json!({})).await;
    assert!(!err && g.starts_with("# Music creator app: commands"), "{}", &g[..80.min(g.len())]);
    c.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn open_song_lists_and_opens() {
    let s = Scratch::new("open");
    let (srv, host) = start(&s);
    let (c, _g) = connect_as(&srv, "claude").await;
    let (t, err) = call(&c, "status", json!({})).await;
    assert!(!err && t.contains("song: none open"), "{t}");
    let (t, err) = call(&c, "run", json!({"commands": "show tracks"})).await;
    assert!(err && t.contains("No song is open"), "{t}");
    let (t, err) = call(&c, "open_song", json!({})).await;
    assert!(!err && t == SONG, "{t}");
    let (t, err) = call(&c, "open_song", json!({"name": "nope"})).await;
    assert!(err && t.contains("No song nope"), "{t}");
    let (t, err) = call(&c, "open_song", json!({"name": SONG})).await;
    assert!(!err && t.starts_with(&format!("Opened {SONG}.")), "{t}");
    assert!(host.open.lock().unwrap().is_some());
    let (t, _) = call(&c, "open_song", json!({})).await;
    assert_eq!(t, format!("{SONG} (open)"));
    let (t, err) = call(&c, "status", json!({})).await;
    assert!(!err, "{t}");
    assert_eq!(
        t,
        format!("song: {SONG} (D# minor, 140 bpm, 24 bars)\nstopped: bar 1:1 (intro)\nloop: bars 1-24 (the whole song)\nrender worker: idle")
    );
    c.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn run_logs_the_agent_as_who() {
    let s = Scratch::new("run");
    let (srv, _) = start(&s);
    let (c, _g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let (t, err) = call(&c, "run", json!({"commands": "# a comment\ntrack add mcp_a vol=-3\nshow tracks"})).await;
    assert!(!err, "{t}");
    assert!(t.contains("ok: 2 commands") && !t.contains('\r'), "{t:?}");
    let log = s.log();
    let mine: Vec<_> = log.iter().filter(|r| r.get(3).is_some_and(|c| c.contains("mcp_a"))).collect();
    assert_eq!(mine.len(), 1, "{log:?}");
    assert_eq!(mine[0][1..], ["agent:claude", "ok", "track add mcp_a vol=-3"]);
    // a wrong argument name is a tool error the agent can read and fix
    let (t, err) = call(&c, "run", json!({"command": "show tracks"})).await;
    assert!(err && t.contains("run takes one argument, commands") && t.contains("got command"), "{t}");
    // a failing line comes back as a tool error in the command's own words
    let (t, err) = call(&c, "run", json!({"commands": "track set mcp_a vol=99"})).await;
    assert!(err && t.contains("line 1 failed"), "{t}");
    assert_eq!(s.log().last().unwrap()[1], "agent:claude");
    c.cancel().await.unwrap();
}

/// At the spending limit `run` refuses the whole batch: no line of it runs, and the song is as it
/// was after the last batch. Lifting the stop lets batches run again.
#[tokio::test(flavor = "multi_thread")]
async fn a_halted_server_runs_no_line_of_a_batch() {
    let s = Scratch::new("halt");
    let (srv, _) = start(&s);
    let (c, _g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let (t, err) = call(&c, "run", json!({"commands": "track add mcp_h1"})).await;
    assert!(!err, "{t}");
    let before = s.log().len();
    srv.halt().set(Some("Today's limit of $1.00 is reached.".into()));
    let (t, err) = call(&c, "run", json!({"commands": "track add mcp_h2\ntrack add mcp_h3"})).await;
    assert!(err && t.contains("Today's limit of $1.00 is reached."), "{t}");
    assert_eq!(s.log().len(), before, "a refused batch logs nothing");
    let (t, _) = call(&c, "run", json!({"commands": "show tracks"})).await;
    assert!(t.contains("Today's limit"), "show is a batch too: {t}");
    srv.halt().set(None);
    let (t, err) = call(&c, "run", json!({"commands": "show tracks"})).await;
    assert!(!err && t.contains("mcp_h1") && !t.contains("mcp_h2") && !t.contains("mcp_h3"), "{t}");
    assert_eq!(srv.halt().running(), 0);
    c.cancel().await.unwrap();
}

/// The who column comes from the token, never from what the client says about itself.
#[tokio::test(flavor = "multi_thread")]
async fn the_token_names_the_agent() {
    let s = Scratch::new("who");
    let (srv, _) = start(&s);
    let a = srv.tokens().issue("claude").unwrap();
    let b = srv.tokens().issue("codex").unwrap();
    let z = srv.tokens().issue("Zed Agent").unwrap();
    assert_eq!(z.name(), "zed-agent");
    // session A's client claims to be Codex in the old header and in its client name
    let ca = connect(&srv, &a, "codex-mcp-client", &[("x-agent-name", "codex")]).await;
    call(&ca, "open_song", json!({"name": SONG})).await;
    call(&ca, "run", json!({"commands": "track add mcp_b"})).await;
    // session B's client claims to be Claude
    let cb = connect(&srv, &b, "claude-code", &[("x-agent-name", "claude")]).await;
    call(&cb, "run", json!({"commands": "track add mcp_c"})).await;
    let cz = connect(&srv, &z, "claude-code", &[]).await;
    call(&cz, "run", json!({"commands": "track add mcp_d"})).await;
    let rows: Vec<(String, String)> = s.log().iter().rev().take(3).map(|r| (r[1].clone(), r[3].clone())).collect();
    assert_eq!(
        rows,
        [
            ("agent:zed-agent".into(), "track add mcp_d".into()),
            ("agent:codex".into(), "track add mcp_c".into()),
            ("agent:claude".into(), "track add mcp_b".into())
        ]
    );
    for k in [ca, cb, cz] {
        k.cancel().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn inbox_text_comes_back_once() {
    let s = Scratch::new("inbox");
    let (srv, _) = start(&s);
    let (c, _g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let inbox = srv.inbox();
    inbox.push("make the hats quieter");
    let (t, err) = call(&c, "run", json!({"commands": "show tracks"})).await;
    assert!(!err, "{t}");
    assert!(t.ends_with("\n\nThe user wrote while you worked: make the hats quieter"), "{t}");
    assert!(inbox.is_empty());
    let (t, _) = call(&c, "run", json!({"commands": "show tracks"})).await;
    assert!(!t.contains("The user wrote"), "{t}");
    // two messages; a failing batch still hands them over
    inbox.push("one");
    inbox.push("two");
    let (t, err) = call(&c, "run", json!({"commands": "nonsense"})).await;
    assert!(err && t.contains("unknown command") && t.ends_with("The user wrote while you worked:\n- one\n- two"), "{t}");
    // other tools leave the inbox alone
    inbox.push("later");
    call(&c, "status", json!({})).await;
    call(&c, "changes", json!({})).await;
    assert_eq!(inbox.drain(), ["later"]);
    c.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_and_picks_run_the_commands() {
    let s = Scratch::new("changes");
    let (srv, _) = start(&s);
    let (c, _g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let (t, err) = call(&c, "changes", json!({})).await;
    assert!(!err, "{t}");
    // a hand edit in the editor (who = user) shows in the agent's next changes
    let song = s.dir.join("songs").join(format!("{SONG}.song.toml"));
    let out = std::process::Command::new(s.settings.python())
        .arg("-I")
        .arg(code().join("tools/music/daw/daw.py"))
        .args(["--who", "user"])
        .arg(&song)
        .args(["track", "add", "hand_edit"])
        .env("MUSIC_SETTINGS", &s.file)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let (t, err) = call(&c, "changes", json!({})).await;
    assert!(!err && t.contains("user") && t.contains("track add hand_edit"), "{t}");
    let (t, _) = call(&c, "changes", json!({})).await;
    assert!(t.contains("no changes by others"), "{t}");
    let (t, err) = call(&c, "picks", json!({})).await;
    assert!(!err && t.contains("no new picks"), "{t}");
    let log = s.log();
    assert!(log.iter().filter(|r| r[3] == "changes" || r[3] == "picks").all(|r| r[1] == "agent:claude"), "{log:?}");
    c.cancel().await.unwrap();
}

/// A batch longer than the call's wait: `run` returns the output so far and says it goes on,
/// a new run is refused while it runs, hand edits still go through, and `status` gives its
/// progress and then the rest of its output, once. The batch's measures hold at a gate, so the
/// batch cannot end before the test lets it: nothing here depends on how fast the machine is.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_batch_goes_on_in_the_background() {
    use crate::session::tests::{gated_sessions_on, Gate};
    let s = Scratch::new("long");
    let model = crate::session::model_settings(&s.settings, &s.file);
    let gate = Gate::new();
    let ss = Arc::new(gated_sessions_on(model, gate.clone()));
    let (srv, _) = start_with(&s, ss.clone(), std::time::Duration::from_millis(300));
    let (c, _g) = connect_as(&srv, "codex").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let song = s.dir.join("songs").join(format!("{SONG}.song.toml"));

    // `run` gives up waiting and returns while the batch is held at its first measure
    let (t, err) = call(&c, "run", json!({"commands": "track add long_a\nmeasure 1-4\nmeasure 5-8\ntrack add long_b"})).await;
    assert!(!err, "{t}");
    assert!(t.contains("The batch is still running (line ") && t.contains("by agent:codex"), "{t}");
    assert!(!t.contains("long_b") && !t.contains("measured bars"), "{t}");
    // every output line shows once across `run` and the `status` calls
    let mut seen: Vec<String> = t.lines().map(String::from).collect();
    gate.wait_started(1);

    // batches stay in order: a new run, changes or picks is refused while it runs
    for (tool, args) in [("run", json!({"commands": "track add never_c"})), ("changes", json!({})), ("picks", json!({}))] {
        let (t, err) = call(&c, tool, args).await;
        assert!(err && t.contains("The last batch is still running") && t.contains("call status"), "{tool}: {t}");
    }
    // a hand edit queues behind the measure at the gate and runs before the batch's next line
    let hand = ss.batch(&song, "user", "track add hand_d");
    gate.open(1);
    let (out, ok) = hand.finish().await;
    assert!(ok, "{out:?}");

    // the batch is held at its second measure, so it is still going
    let (t, _) = call(&c, "status", json!({})).await;
    assert!(t.contains("batch: still running, line "), "{t}");
    seen.extend(t.lines().map(String::from));
    // follow it to the end
    gate.open(1);
    let mut last;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        assert!(std::time::Instant::now() < deadline, "the batch never ended: {seen:?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        last = call(&c, "status", json!({})).await.0;
        seen.extend(last.lines().map(String::from));
        if last.contains("batch: ended") {
            break;
        }
    }
    assert!(last.contains("batch: ended after") && last.contains("by agent:codex"), "{last}");
    // the output lines themselves: a status line can name the line it is on ("track add long_b")
    for want in ["added long_a", "measured bars 1-4", "measured bars 5-8", "added long_b", "ok: 4 commands"] {
        assert_eq!(seen.iter().filter(|l| l.contains(want)).count(), 1, "{want}: {seen:?}");
    }
    // the hand edit made during the batch is in its waiting line
    assert!(seen.iter().any(|l| l.contains("1 hand edit")), "{seen:?}");
    let (t, _) = call(&c, "status", json!({})).await;
    assert!(!t.contains("batch:"), "{t}");
    // the next run goes through
    let (t, err) = call(&c, "run", json!({"commands": "track add after_e"})).await;
    assert!(!err && t.contains("ok: 1 command"), "{t}");

    let rows: Vec<String> = s.log().iter().filter(|r| r[3].starts_with("track add")).map(|r| format!("{} {}", r[1], r[3])).collect();
    assert_eq!(
        rows,
        [
            "agent:codex track add long_a",
            "user track add hand_d",
            "agent:codex track add long_b",
            "agent:codex track add after_e"
        ]
    );
    c.cancel().await.unwrap();
}

/// The app's own audio (the Rust renderer, no Python bridge) behind the real server, with no
/// Python on PATH: `status`, then `run` with `render 1 nomp3` and `measure 1`. Renders with the
/// real plugins and samples of the tools folder, so it is opt-in:
/// `cargo test --release -p music-editor-core mcp::tests::renders_without_python -- --ignored`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "renders the test riddim with the real plugins"]
async fn renders_without_python() {
    // no folder with a python on PATH; the Rust audio side never looks for one
    let path = std::env::var_os("PATH").unwrap_or_default();
    let keep: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|d| !d.join("python.exe").exists() && !d.join("python3.exe").exists() && !d.join("python").exists())
        .collect();
    std::env::set_var("PATH", std::env::join_paths(keep).unwrap());
    assert!(std::process::Command::new("python").arg("--version").output().is_err(), "python is still on PATH");

    let s = Scratch::without_python_check("rust");
    let ss = Arc::new(Sessions::start(crate::session::model_settings(&s.settings, &s.file), crate::session::Audio::rust(&s.settings), None).unwrap());
    let (srv, _) = start_with(&s, ss, RUN_WAIT);
    let (c, _g) = connect_as(&srv, "claude").await;
    let (t, err) = call(&c, "open_song", json!({"name": SONG})).await;
    assert!(!err, "{t}");
    let (t, err) = call(&c, "status", json!({})).await;
    assert!(!err && t.contains(&format!("song: {SONG}")) && t.contains("140"), "{t}");
    let (t, err) = call(&c, "run", json!({"commands": "render 1 nomp3
measure 1"})).await;
    assert!(!err, "{t}");
    assert!(t.contains("ok: 2 commands"), "{t}");
    let renders = s.dir.join("reports").join(SONG);
    let wav = std::fs::read_dir(&renders).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).any(|p| p.to_string_lossy().ends_with(".wav"));
    let all = std::fs::read_dir(renders.join("renders")).map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default();
    assert!(wav || all.iter().any(|p| p.extension().is_some_and(|x| x == "wav")), "no render in {}: {all:?}", renders.display());
    c.cancel().await.unwrap();
}

#[test]
fn bar_and_loop_text_follow_tempo_and_signature_changes() {
    use music_model::timing::{SigMark, TempoMark, Timing};
    // 120 bpm; 7/8 from bar 2 (3.5 beats, 1.75 s); 60 bpm from bar 3 (3.5 s a bar)
    let text = "[song]\nname = \"t\"\nbpm = 120.0\nbars = 8\nsections = [{ name = \"a\", bars = [1, 2] }, { name = \"b\", bars = [3, 8] }]\n\n[[tempo]]\nbar = 3\nbpm = 60.0\n\n[[signature]]\nbar = 2\nnum = 7\nden = 8\n";
    let song = Song::parse(text).unwrap();
    let g = song.grid(48000);
    let t = Timing::new(120.0, &[TempoMark { bar: 3, bpm: music_model::song::Num::i(60), ramp: false }], &[SigMark { bar: 2, num: 7, den: 8 }]).unwrap();
    assert_eq!(bar_beat(0, &g), "1:1");
    assert_eq!(bar_beat(96000, &g), "2:1");
    assert_eq!(bar_beat(96000 + 3 * 24000, &g), "2:4");
    assert_eq!(bar_beat(180000, &g), "3:1");
    assert_eq!(bar_beat(180000 + 48000, &g), "3:2");
    assert_eq!(bar_beat(180000 + 72000, &g), "3:2.5");
    // the same bar and beat as the song's timing
    for f in [0u64, 50000, 96000, 150000, 179000, 180000, 230000, 347000, 348000, 400000] {
        let bar_pos = t.time_bar(f as f64 / 48000.0);
        let (bar, beat) = (bar_pos.floor() as i64, t.beat_at(bar_pos) - t.beat_at(bar_pos.floor()) + 1.0);
        let want = format!("{}:{}", bar, trim_num((beat * 100.0).round() / 100.0));
        assert_eq!(bar_beat(f, &g), want, "frame {f}");
    }
    let mut st = Status {
        song_name: "t".into(),
        song_path: Some("t.song.toml".into()),
        bpm: 120.0,
        bars: 8,
        sections: vec![("a".into(), [1, 2]), ("b".into(), [3, 8])],
        playing: true,
        pos: 180000 + 48000,
        loop_frames: (96000, 348000),
        sr: 48000,
        grid: Some(g),
        ..Status::default()
    };
    assert_eq!(status_text(&st), "song: t (120 bpm, 8 bars)\nplaying: bar 3:2 (b)\nloop: bars 2-3\nrender worker: idle");
    st.pos = 96000 + 24000;
    assert!(status_text(&st).contains("playing: bar 2:2 (a)\n"));
}

#[test]
fn bar_and_loop_text() {
    let g = BarGrid::new(120.0, 8, 48000); // 2 s a bar
    assert_eq!(bar_beat(0, &g), "1:1");
    assert_eq!(bar_beat(96000, &g), "2:1");
    assert_eq!(bar_beat(96000 + 36000, &g), "2:2.5");
    let mut st = Status {
        song_name: "x".into(),
        song_path: Some("x.song.toml".into()),
        bpm: 120.0,
        bars: 8,
        sections: vec![("intro".into(), [1, 4]), ("drop".into(), [5, 8])],
        playing: true,
        pos: 96000 * 4 + 24000,
        loop_frames: (96000 * 4, 96000 * 6),
        sr: 48000,
        rendering: true,
        ..Status::default()
    };
    assert_eq!(status_text(&st), "song: x (120 bpm, 8 bars)\nplaying: bar 5:2 (drop)\nloop: bars 5-6\nrender worker: busy");
    st.loop_frames = (96000 * 2, 96000 * 3);
    st.error = "bad clip".into();
    assert!(status_text(&st).ends_with("loop: bar 3\nrender worker: busy\nerror: bad clip"));
    st.loop_frames = (12000, 96000);
    assert!(status_text(&st).contains("loop: 1:1.5 to 2:1\n"));
}
