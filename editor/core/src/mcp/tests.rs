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
        Scratch::without_python_check(tag)
    }

    fn without_python_check(tag: &str) -> Scratch {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("music_mcp_{}_{tag}_{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("songs")).unwrap();
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        let code = code();
        let real = Settings::load_from(&settings_file(), &code).unwrap();
        let file = dir.join("settings.toml");
        std::fs::write(
            &file,
            format!(
                "tools = {}\nprojects = {}\nsong_folders = [{}]\nreports = {}\nsample_folders = [{}]\n",
                toml_path(&real.tools),
                toml_path(&dir.join("projects")),
                toml_path(&dir.join("songs")),
                toml_path(&dir.join("reports")),
                toml_path(&dir.join("lib"))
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
    /// The transport the tests watch: what the editor was asked to do, and whether it plays or records.
    calls: Mutex<Vec<Transport>>,
    playing: std::sync::atomic::AtomicBool,
    recording: std::sync::atomic::AtomicBool,
    may: Mutex<AgentTransport>,
    /// The scratch settings file (plugin stars go here, never to the user's file).
    file: PathBuf,
    /// The presets the stand-in plugin host reports.
    presets: Mutex<Vec<String>>,
    /// A song the stand-in editor was asked to open and hasn't opened yet.
    opening: Mutex<Option<PathBuf>>,
    /// The sample folder scan: where it is, and whether the next one fails.
    scan: Arc<Mutex<Scan>>,
    scan_fails: std::sync::atomic::AtomicBool,
}

impl FakeHost {
    fn new(settings: Settings, file: PathBuf) -> FakeHost {
        FakeHost {
            file,
            presets: Mutex::new(vec!["Pad/Warm".into(), "Lead".into()]),
            opening: Mutex::new(None),
            scan: Arc::new(Mutex::new(Scan::Idle)),
            scan_fails: Default::default(),
            settings,
            open: Mutex::new(None),
            calls: Mutex::new(vec![]),
            playing: Default::default(),
            recording: Default::default(),
            may: Mutex::new(AgentTransport::default()),
        }
    }
    fn calls(&self) -> Vec<Transport> {
        self.calls.lock().unwrap().clone()
    }
    fn set_may(&self, play: bool, record: bool) {
        *self.may.lock().unwrap() = AgentTransport { play, record };
    }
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
            playing: self.playing.load(Ordering::SeqCst),
            pos: 0,
            loop_frames: (0, g.end()),
            sr: 48000,
            grid: Some(g.clone()),
            rendering: false,
            error: String::new(),
            opening: self.opening.lock().unwrap().clone(),
        }
    }
    fn agent_transport(&self) -> AgentTransport {
        *self.may.lock().unwrap()
    }
    fn recording(&self) -> bool {
        self.recording.load(Ordering::SeqCst)
    }
    fn transport(&self, a: Transport) -> Result<(), String> {
        match &a {
            Transport::Play => self.playing.store(true, Ordering::SeqCst),
            Transport::Stop => self.playing.store(false, Ordering::SeqCst),
            Transport::RecordStart(_) => {
                self.recording.store(true, Ordering::SeqCst);
                self.playing.store(true, Ordering::SeqCst);
            }
            Transport::RecordStop { .. } => {
                self.recording.store(false, Ordering::SeqCst);
                self.playing.store(false, Ordering::SeqCst);
            }
            _ => {}
        }
        self.calls.lock().unwrap().push(a);
        Ok(())
    }
    fn live_levels(&self) -> Option<Value> {
        Some(json!({ "outputs": { "kick": 0.5, "bass": 0.25 }, "master": 0.8, "lufs": -14.0 }))
    }
    // The page's project actions are the app's; here the same core functions the app's handlers call
    // run without the window around them.
    fn settings_now(&self) -> Option<Settings> {
        Some(self.settings.clone())
    }
    fn settings_file(&self) -> PathBuf {
        self.file.clone()
    }
    fn plugins(&self) -> Box<dyn music_model::seams::Plugins> {
        Box::new(StandInPlugins(self.presets.lock().unwrap().clone()))
    }
    fn save_as(&self, name: &str, parent: &Path) -> Result<PathBuf, String> {
        let song = self.open.lock().unwrap().clone().ok_or("No project is open.")?;
        let copy = crate::project::save_as(&self.settings, &song, parent, name)?;
        *self.open.lock().unwrap() = Some(copy.clone());
        Ok(copy)
    }
    fn rename(&self, name: &str) -> Result<PathBuf, String> {
        let song = self.open.lock().unwrap().clone().ok_or("No project is open.")?;
        let new = crate::project::rename(&self.settings, &song, name)?;
        *self.open.lock().unwrap() = Some(new.clone());
        Ok(new)
    }
    fn import_audio(&self, files: Vec<PathBuf>) -> Result<Vec<String>, String> {
        let song = self.open.lock().unwrap().clone().ok_or("No project is open.")?;
        crate::project::import_audio(&self.settings, &song, &files)
    }
    fn open_backup(&self, sessions: &Sessions, name: &str, who: &str) -> Result<(Option<String>, bool), String> {
        let song = self.open.lock().unwrap().clone().ok_or("No project is open.")?;
        tokio::runtime::Handle::current().block_on(crate::backups::open_after_version(sessions, &song, name, 10, who))
    }
    fn restore_version(&self, sessions: &Sessions, hash: &str, who: &str) -> Result<crate::versions::Restored, String> {
        let song = self.open.lock().unwrap().clone().ok_or("No project is open.")?;
        tokio::runtime::Handle::current().block_on(crate::versions::restore_as(sessions, &song, hash, who))
    }
    fn samples_rescan(&self) -> Result<(), String> {
        let mut st = self.scan.lock().unwrap();
        if *st == Scan::Running {
            return Err("A scan is running.".into());
        }
        *st = Scan::Running;
        let (scan, fails) = (self.scan.clone(), self.scan_fails.load(Ordering::SeqCst));
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            *scan.lock().unwrap() = Scan::Done { ok: !fails, error: if fails { "library.py: no index folder".into() } else { String::new() } };
        });
        Ok(())
    }
    fn samples_scan(&self) -> Scan {
        self.scan.lock().unwrap().clone()
    }
}

/// A plugin host whose plugin reports a list of presets.
struct StandInPlugins(Vec<String>);

impl music_model::seams::Plugins for StandInPlugins {
    fn list(&mut self) -> music_model::seams::SR<Vec<music_model::seams::PluginDesc>> {
        Ok(vec![])
    }
    fn params(&mut self, _: &str) -> music_model::seams::SR<Vec<music_model::seams::PluginParamDesc>> {
        Ok(vec![])
    }
    fn presets(&mut self, _: &str) -> music_model::seams::SR<Vec<String>> {
        Ok(self.0.clone())
    }
    fn preset_state(&mut self, _: &str, _: &str) -> music_model::seams::SR<Vec<u8>> {
        Ok(vec![])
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
    let host = Arc::new(FakeHost::new(s.settings.clone(), s.file.clone()));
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

/// A client for the tests that need no particular agent name. Its session has had the
/// instructions, as a session of the app's chat has (`Grant::told`), so each result is only the
/// tool's own.
async fn connect_as(srv: &McpServer, name: &str) -> (Client, Grant) {
    let g = srv.tokens().issue(name).unwrap();
    g.told();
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
    let host = Arc::new(FakeHost::new(s.settings.clone(), s.file.clone()));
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
    // the initialize reply only says where the instructions are: clients cut this field short
    let pointer = info.instructions.as_deref().unwrap();
    assert_eq!(pointer, crate::mcp::tools::POINTER);
    assert!(pointer.chars().count() <= 600 && pointer.contains("call guide with the topic instructions"), "{pointer}");
    let tools = c.list_all_tools().await.unwrap();
    let mut names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "backups", "changes", "guide", "import_audio", "import_midi", "levels", "loop", "open_backup", "open_song", "picks", "play",
            "plugin_favourite", "plugin_presets", "record", "rename_project", "rescan_samples", "restore_version", "run", "save_as", "save_file", "seek",
            "status", "stop", "versions"
        ]
    );
    // Codex's `auto` approval mode asks before a tool unless it is read-only, or neither
    // destructive nor open-world (codex-rs core/src/mcp_tool_call.rs, requires_mcp_tool_approval)
    for t in &tools {
        let a = t.annotations.as_ref().unwrap_or_else(|| panic!("{} has no annotations", t.name));
        let asks = a.destructive_hint == Some(true)
            || (!a.read_only_hint.unwrap_or(false) && (a.destructive_hint.unwrap_or(true) || a.open_world_hint.unwrap_or(true)));
        assert!(!asks, "Codex would ask before {}", t.name);
    }
    // guide takes an optional topic
    let guide = tools.iter().find(|t| t.name == "guide").unwrap();
    assert_eq!(guide.input_schema["properties"]["topic"]["type"], "string");
    assert!(guide.input_schema.get("required").is_none());
    assert!(guide.description.as_deref().unwrap().contains("Call it first"));
    let (g, err) = call(&c, "guide", json!({})).await;
    assert!(!err && g.starts_with("# Song agent guide"), "{}", &g[..80.min(g.len())]);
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
    // `command` is taken as `commands`
    let (t, err) = call(&c, "run", json!({"command": "show tracks"})).await;
    assert!(!err && t.contains("ok: 1 command"), "{t}");
    // any other argument name is a tool error the agent can read and fix
    let (t, err) = call(&c, "run", json!({"lines": "show tracks"})).await;
    assert!(err && t.contains("run takes one argument, commands") && t.contains("got lines"), "{t}");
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
    if !s.settings.python().exists() {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "SKIPPED changes_and_picks_run_the_commands: no Python venv at {} (tools/music/setup.py)", s.settings.python().display());
        return;
    }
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

/// A call made while the editor is still opening a song (a song with many plugins can keep it
/// busy) waits for it, so it acts on that song and not on the one open before.
#[tokio::test(flavor = "multi_thread")]
async fn calls_wait_for_a_song_the_editor_is_still_opening() {
    let s = Scratch::new("open_wait");
    let (srv, host) = start_with(&s, sessions(&s), std::time::Duration::from_secs(2));
    let (c, _g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let song = s.settings.songs().into_iter().find(|(n, _)| n == SONG).unwrap().1;
    // status says which song is still opening
    *host.opening.lock().unwrap() = Some(song.clone());
    let (t, err) = call(&c, "status", json!({})).await;
    assert!(!err && t.starts_with(&format!("opening: {SONG} (the editor is still opening it")), "{t}");
    // a run waits until it is open, so it goes to that song and not to the one before
    let h = host.clone();
    let t0 = std::time::Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        *h.opening.lock().unwrap() = None;
    });
    let (t, err) = call(&c, "run", json!({"commands": "track add opened_a"})).await;
    assert!(!err && t0.elapsed() >= std::time::Duration::from_millis(350), "{t}");
    // still opening past the wait: the call says so and runs nothing
    *host.opening.lock().unwrap() = Some(song.clone());
    let (t, err) = call(&c, "run", json!({"commands": "track add never_a"})).await;
    assert!(err && t.starts_with(&format!("The editor is still opening {SONG}.")), "{t}");
    *host.opening.lock().unwrap() = None;
    assert!(!std::fs::read_to_string(&song).unwrap().contains("never_a"));
}

/// A `levels` render longer than the call's wait goes on in the background as a long `run` does:
/// the call says so and how to read it, a new run is refused while it renders, and `status`
/// follows it to its end. The render holds at a gate, so nothing depends on the machine's speed.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_levels_render_goes_on_in_the_background() {
    use crate::session::tests::{gated_render_sessions_on, Gate};
    let s = Scratch::new("long_levels");
    let model = crate::session::model_settings(&s.settings, &s.file);
    let gate = Gate::new();
    let ss = Arc::new(gated_render_sessions_on(model, gate.clone()));
    let (srv, _) = start_with(&s, ss.clone(), std::time::Duration::from_millis(300));
    let (c, _g) = connect_as(&srv, "codex").await;
    call(&c, "open_song", json!({"name": SONG})).await;

    let (t, err) = call(&c, "levels", json!({"render": "1-4"})).await;
    assert!(!err, "{t}");
    assert!(t.contains("The render is still running (line 1 of 1: render 1-4") && t.contains("levels with no render"), "{t}");
    gate.wait_started(1);
    let (t, err) = call(&c, "run", json!({"commands": "track add never_a"})).await;
    assert!(err && t.contains("The last batch is still running"), "{t}");

    gate.open(1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut seen = String::new();
    loop {
        assert!(std::time::Instant::now() < deadline, "the render never ended: {seen}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let t = call(&c, "status", json!({})).await.0;
        seen.push_str(&t);
        seen.push('\n');
        if t.contains("batch: ended") {
            break;
        }
    }
    // the test's renderer fails once the gate opens: the end says so
    assert!(seen.contains("no render in this test"), "{seen}");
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

/// `status wait=true` waits for a batch running in the background: while the batch is held it
/// returns after the run wait with the batch still running, and once the batch can end, one call
/// returns its end. The batch's measures hold at a gate, as in the test above.
#[tokio::test(flavor = "multi_thread")]
async fn status_can_wait_for_a_background_batch() {
    use crate::session::tests::{gated_sessions_on, Gate};
    let s = Scratch::new("statuswait");
    let model = crate::session::model_settings(&s.settings, &s.file);
    let gate = Gate::new();
    let ss = Arc::new(gated_sessions_on(model, gate.clone()));
    let wait = std::time::Duration::from_millis(600);
    let (srv, _) = start_with(&s, ss.clone(), wait);
    let (c, _g) = connect_as(&srv, "codex").await;
    call(&c, "open_song", json!({"name": SONG})).await;

    let (t, err) = call(&c, "run", json!({"commands": "track add wait_a\nmeasure 1-4\ntrack add wait_b"})).await;
    assert!(!err && t.contains("The batch is still running (line "), "{t}");
    gate.wait_started(1);

    // held at the gate: the wait runs out and the batch is still running
    let started = std::time::Instant::now();
    let (t, err) = call(&c, "status", json!({"wait": true})).await;
    assert!(!err && t.contains("batch: still running"), "{t}");
    assert!(started.elapsed() >= wait - std::time::Duration::from_millis(50), "returned after {:?}", started.elapsed());

    // let it end: one waiting call sees the end and the rest of the output (a client with the
    // old tool list sends the flag as text)
    gate.open(1);
    let (t, err) = call(&c, "status", json!({"wait": "true"})).await;
    assert!(!err && t.contains("batch: ended after") && t.contains("added wait_b"), "{t}");

    // with no batch it answers at once
    let started = std::time::Instant::now();
    let (t, err) = call(&c, "status", json!({"wait": true})).await;
    assert!(!err && !t.contains("batch:"), "{t}");
    assert!(started.elapsed() < wait, "took {:?}", started.elapsed());
    c.cancel().await.unwrap();
}

/// A song can't be opened under a batch that still runs: the batch's later lines would go on in
/// the song opened under it. The call says so, and once the batch has ended the song opens.
#[tokio::test(flavor = "multi_thread")]
async fn a_song_does_not_open_under_a_running_batch() {
    use crate::session::tests::{gated_sessions_on, Gate};
    let s = Scratch::new("openbusy");
    let model = crate::session::model_settings(&s.settings, &s.file);
    let gate = Gate::new();
    let ss = Arc::new(gated_sessions_on(model, gate.clone()));
    let (srv, _) = start_with(&s, ss.clone(), std::time::Duration::from_millis(600));
    let (c, _g) = connect_as(&srv, "codex").await;
    call(&c, "open_song", json!({"name": SONG})).await;

    let (t, err) = call(&c, "run", json!({"commands": "track add busy_a\nmeasure 1-4\ntrack add busy_b"})).await;
    assert!(!err && t.contains("The batch is still running (line "), "{t}");
    gate.wait_started(1);
    let (t, err) = call(&c, "open_song", json!({"name": SONG})).await;
    assert!(err && t.contains("The last batch is still running"), "{t}");

    gate.open(1);
    let (t, err) = call(&c, "status", json!({"wait": true})).await;
    assert!(!err && t.contains("batch: ended after") && t.contains("added busy_b"), "{t}");
    let (t, err) = call(&c, "open_song", json!({"name": SONG})).await;
    assert!(!err && t.contains("Opened"), "{t}");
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

/// How long the check after a batch takes on a 6-track, 64-bar house song (kit, organ bass, piano,
/// organ stabs, two returns) for 8, 16 and 64 changed bars, with no limit on the bars it renders.
/// Needs the instrument recordings: `MUSIC_INSTRUMENTS` or the repository's instruments/. Prints the times:
/// `cargo test --release -p music-editor-core --lib mcp::tests::check_after_batch_timing -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "renders a 64-bar song with the instrument recordings"]
async fn check_after_batch_timing() {
    let s = Scratch::without_python_check("timing");
    let folder = std::env::var("MUSIC_INSTRUMENTS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../instruments").into());
    assert!(Path::new(&folder).is_dir(), "no instrument folder at {folder}");
    let mut text = std::fs::read_to_string(&s.file).unwrap();
    text.push_str(&format!("instrument_folders = [{}]\n", toml_path(Path::new(&folder))));
    std::fs::write(&s.file, text).unwrap();
    let settings = Settings::load_from(&s.file, &code()).unwrap();
    let song = std::fs::read_to_string(code().join("editor/core/tests/data/house_6_tracks.song.toml")).unwrap().replacen("name = \"untitled_1\"", &format!("name = \"{SONG}\""), 1);
    std::fs::write(s.dir.join("songs").join(format!("{SONG}.song.toml")), song).unwrap();

    let ss = Arc::new(Sessions::start(crate::session::model_settings(&settings, &s.file), crate::session::Audio::rust(&settings), None).unwrap());
    let (srv, _) = start_with(&s, ss.clone(), std::time::Duration::from_secs(600));
    let times: Arc<Mutex<Vec<(usize, f64)>>> = Default::default();
    let most = Arc::new(std::sync::atomic::AtomicI64::new(1000));
    let (t2, set2, m2) = (times.clone(), settings.clone(), most.clone());
    ss.set_after_batch(Arc::new(move |sess, bars| {
        let at = std::time::Instant::now();
        let out = in_batch::check_bars(&set2, sess, bars, m2.load(Ordering::SeqCst));
        t2.lock().unwrap().push((bars.len(), at.elapsed().as_secs_f64()));
        out
    }));
    let (c, _g) = connect_as(&srv, "claude").await;
    let (t, err) = call(&c, "open_song", json!({"name": SONG})).await;
    assert!(!err, "{t}");
    // the first render loads the recordings; the agent's later batches find them loaded
    let (t, err) = call(&c, "run", json!({"commands": "render 1-2 nomp3"})).await;
    assert!(!err, "{t}");
    for (want, cmd, limit) in [
        (8, "clip bass 1-8 notes \"1 - - 1 - - 1 - | 1 - - 1 - 5, - -\"", 1000),
        (16, "clip bass 33-48 notes \"1 - - 1 - - 1 - | 1 - - 1 - 5, - -\"", 1000),
        (64, "fx room add plate decay=0.6", 1000),
        // what an agent gets: the first in_batch::AUTO_BARS of them
        (64, "fx room add plate decay=0.5", in_batch::AUTO_BARS),
    ] {
        most.store(limit, Ordering::SeqCst);
        let at = std::time::Instant::now();
        let (t, err) = call(&c, "run", json!({"commands": cmd})).await;
        let whole = at.elapsed().as_secs_f64();
        assert!(!err, "{t}");
        let (bars, check) = *times.lock().unwrap().last().expect("no check ran");
        assert_eq!(bars, want, "{t}");
        println!("{want} bars changed, at most {limit} measured: check {check:.1} s, whole run {whole:.1} s\n{t}\n");
    }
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

// ------------------------------------------------------------------ transport and levels

use std::sync::atomic::Ordering as AtomicOrdering;

/// A client on a server whose editor has the scratch song open, with a turn running.
async fn with_turn(tag: &str) -> (Scratch, McpServer, Arc<FakeHost>, Client, Grant, TurnGuard) {
    let s = Scratch::new(tag);
    let (srv, host) = start(&s);
    let (c, g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let turn = srv.turn().enter();
    (s, srv, host, c, g, turn)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_transport_tools_play_seek_loop_and_stop() {
    let (_s, _srv, host, c, _g, _turn) = with_turn("tr_basic").await;
    // the scratch song: 24 bars at 140 bpm, a section named intro
    let (t, err) = call(&c, "seek", json!({"to": 9})).await;
    assert!(!err && t == "At bar 9.", "{t}");
    let (t, err) = call(&c, "loop", json!({"from": 9, "to": 12})).await;
    assert!(!err && t == "Looping bars 9-12.", "{t}");
    let (t, err) = call(&c, "loop", json!({"section": "INTRO"})).await;
    assert!(!err && t.starts_with("Looping bars 1-"), "{t}");
    let (t, err) = call(&c, "loop", json!({"all": true})).await;
    assert!(!err && t == "Looping the whole song.", "{t}");
    let (t, err) = call(&c, "play", json!({"from": "intro"})).await;
    assert!(!err && t == "Playing from bar 1.", "{t}");
    let (t, err) = call(&c, "stop", json!({})).await;
    assert!(!err && t == "Stopped.", "{t}");
    let (t, _) = call(&c, "stop", json!({})).await;
    assert_eq!(t, "Already stopped.");
    let calls = host.calls();
    let g = |b: u64| BarGrid::new(140.0, 24, 48000).line(b);
    assert_eq!(
        calls,
        [
            Transport::Seek(g(8)),
            Transport::Loop(g(8), g(12)),
            Transport::Loop(g(0), calls_loop_end(&calls)),
            Transport::Loop(0, g(24)),
            Transport::Seek(g(0)),
            Transport::Play,
            Transport::Stop
        ]
    );
}

/// The end frame of the intro section's loop, as the server sent it.
fn calls_loop_end(calls: &[Transport]) -> u64 {
    match calls[2] {
        Transport::Loop(_, b) => b,
        _ => panic!("{calls:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_positions_are_refused_in_plain_words() {
    let (_s, _srv, host, c, _g, _turn) = with_turn("tr_bad").await;
    let (t, err) = call(&c, "seek", json!({"to": 99})).await;
    assert!(err && t == "Bar 99 is outside the song: bars 1-24.", "{t}");
    let (t, err) = call(&c, "seek", json!({"to": "nowhere"})).await;
    assert!(err && t.starts_with("No section nowhere. The sections:"), "{t}");
    let (t, err) = call(&c, "seek", json!({})).await;
    assert!(err && t.contains("seek takes to"), "{t}");
    let (t, err) = call(&c, "loop", json!({"from": 5})).await;
    assert!(err && t.contains("Give both from and to"), "{t}");
    let (t, err) = call(&c, "loop", json!({"from": 9, "to": 5})).await;
    assert!(err && t.contains("from comes after to"), "{t}");
    let (t, err) = call(&c, "loop", json!({})).await;
    assert!(err && t.contains("loop takes section, all, or from and to"), "{t}");
    assert!(host.calls().is_empty(), "a refused call does nothing: {:?}", host.calls());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_transport_needs_a_song_and_a_running_turn() {
    let s = Scratch::new("tr_turn");
    let (srv, host) = start(&s);
    let (c, _g) = connect_as(&srv, "claude").await;
    let (t, err) = call(&c, "play", json!({})).await;
    assert!(err && t.contains("No song is open"), "{t}");
    call(&c, "open_song", json!({"name": SONG})).await;
    let (t, err) = call(&c, "play", json!({})).await;
    assert!(err && t == "The transport works only during your turn.", "{t}");
    for (tool, args) in [("seek", json!({"to": 2})), ("loop", json!({"all": true})), ("stop", json!({})), ("record", json!({"action": "start", "track": "x"}))] {
        let (t, err) = call(&c, tool, args).await;
        assert!(err && t.contains("during your turn"), "{tool}: {t}");
    }
    assert!(host.calls().is_empty());
    {
        let _turn = srv.turn().enter();
        let (t, err) = call(&c, "play", json!({})).await;
        assert!(!err, "{t}");
    }
    // the turn is over: the playback stays, and the agent can no longer touch it
    assert!(host.playing.load(AtomicOrdering::SeqCst));
    let (t, err) = call(&c, "stop", json!({})).await;
    assert!(err && t.contains("during your turn"), "{t}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_play_setting_gates_play_seek_and_loop() {
    let (_s, _srv, host, c, _g, _turn) = with_turn("tr_set").await;
    host.set_may(false, false);
    for (tool, args) in [("play", json!({})), ("seek", json!({"to": 2})), ("loop", json!({"all": true}))] {
        let (t, err) = call(&c, tool, args).await;
        assert!(err && t.starts_with("The user has not allowed the agent to play."), "{tool}: {t}");
    }
    assert!(host.calls().is_empty());
    host.set_may(true, false);
    let (t, err) = call(&c, "play", json!({})).await;
    assert!(!err, "the setting is read at each call: {t}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_never_takes_over_the_users_playback() {
    let (_s, _srv, host, c, _g, _turn) = with_turn("tr_user").await;
    host.playing.store(true, AtomicOrdering::SeqCst); // the user pressed play
    for (tool, args) in [("play", json!({})), ("play", json!({"from": 3})), ("stop", json!({})), ("seek", json!({"to": 2})), ("loop", json!({"all": true}))] {
        let (t, err) = call(&c, tool, args).await;
        assert!(err && t.starts_with("The user is playing the song"), "{tool}: {t}");
    }
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    // once the user stops, the agent may start, and then stop what it started
    host.playing.store(false, AtomicOrdering::SeqCst);
    assert!(!call(&c, "play", json!({})).await.1);
    let (t, err) = call(&c, "stop", json!({})).await;
    assert!(!err && t == "Stopped.", "{t}");
}

#[tokio::test(flavor = "multi_thread")]
async fn record_is_off_until_the_user_allows_it() {
    let (_s, _srv, host, c, _g, _turn) = with_turn("tr_rec").await;
    let start = json!({"action": "start", "track": "vox"});
    let (t, err) = call(&c, "record", start.clone()).await;
    assert!(err && t.starts_with("The user has not allowed the agent to record."), "{t}");
    assert!(host.calls().is_empty() && !host.recording.load(AtomicOrdering::SeqCst));
    host.set_may(true, true);
    let (t, err) = call(&c, "record", json!({"action": "start"})).await;
    assert!(err && t.contains("record start takes track"), "{t}");
    let (t, err) = call(&c, "record", json!({"action": "start", "track": "vox", "from": 5, "count_in": 9})).await;
    assert!(err && t.contains("count_in is 0 to 4"), "{t}");
    let (t, err) = call(&c, "record", json!({"action": "pause"})).await;
    assert!(err && t.contains("start, stop or cancel"), "{t}");
    let (t, err) = call(&c, "record", json!({"action": "stop"})).await;
    assert!(err && t.contains("no recording pass running"), "{t}");
    let (t, err) = call(&c, "record", json!({"action": "start", "track": "vox", "from": 5, "punch_from": 6, "punch_to": 7})).await;
    assert!(!err && t.starts_with("Recording on vox from bar 5."), "{t}");
    assert_eq!(
        host.calls(),
        [Transport::RecordStart(RecordPass { track: "vox".into(), from_bar: 5, punch: Some((6, 7)), loop_bars: None, count_in: 1 })]
    );
    // while the pass runs the transport is busy, and a second pass is refused
    for (tool, args) in [("play", json!({})), ("stop", json!({})), ("seek", json!({"to": 2})), ("loop", json!({"all": true})), ("record", start.clone())] {
        let (t, err) = call(&c, tool, args).await;
        assert!(err && t.starts_with("A recording pass is running."), "{tool}: {t}");
    }
    // the setting may be switched off meanwhile; the agent can still end its own pass
    host.set_may(false, false);
    let (t, err) = call(&c, "record", json!({"action": "cancel"})).await;
    assert!(!err && t.starts_with("Cancelled."), "{t}");
    assert_eq!(host.calls().last(), Some(&Transport::RecordStop { keep: false }));
    assert!(!host.recording.load(AtomicOrdering::SeqCst));
}

#[tokio::test(flavor = "multi_thread")]
async fn record_does_not_start_over_playback() {
    let (_s, _srv, host, c, _g, _turn) = with_turn("tr_rec_play").await;
    host.set_may(true, true);
    host.playing.store(true, AtomicOrdering::SeqCst);
    let (t, err) = call(&c, "record", json!({"action": "start", "track": "vox"})).await;
    assert!(err && t == "Stop playing before you record.", "{t}");
    assert!(host.calls().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_recording_pass_ends_with_its_turn() {
    let (_s, srv, host, c, _g, turn) = with_turn("tr_rec_end").await;
    host.set_may(true, true);
    assert!(!call(&c, "record", json!({"action": "start", "track": "vox"})).await.1);
    assert!(host.recording.load(AtomicOrdering::SeqCst));
    drop(turn);
    assert!(!srv.turn().running());
    assert!(!host.recording.load(AtomicOrdering::SeqCst), "the pass stops with the turn");
    assert_eq!(host.calls().last(), Some(&Transport::RecordStop { keep: true }), "and keeps its takes");
}

/// While the user records, no tool runs except status and guide.
#[tokio::test(flavor = "multi_thread")]
async fn no_tool_runs_while_the_user_records() {
    let (s, _srv, host, c, _g, _turn) = with_turn("tr_user_rec").await;
    host.set_may(true, true);
    host.recording.store(true, AtomicOrdering::SeqCst); // the user pressed record
    let log_before = s.log().len();
    let cases = [
        ("play", json!({})),
        ("stop", json!({})),
        ("seek", json!({"to": 2})),
        ("loop", json!({"all": true})),
        ("record", json!({"action": "start", "track": "vox"})),
        ("record", json!({"action": "stop"})),
        ("run", json!({"commands": "track add rec_blocked"})),
        ("changes", json!({})),
        ("picks", json!({})),
        ("levels", json!({"render": "all"})),
        ("levels", json!({"source": "live"})),
        ("open_song", json!({"name": SONG})),
        ("open_song", json!({})),
    ];
    for (tool, args) in cases {
        let (t, err) = call(&c, tool, args).await;
        assert!(err && t.starts_with("The user is recording."), "{tool}: {t}");
    }
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    assert_eq!(s.log().len(), log_before, "no command ran");
    let (t, err) = call(&c, "status", json!({})).await;
    assert!(!err && t.contains("song:"), "{t}");
    let (g, err) = call(&c, "guide", json!({})).await;
    assert!(!err && g.starts_with("# Song agent guide"));
    let (g, err) = call(&c, "guide", json!({"topic": "levels"})).await;
    assert!(!err && g.starts_with("# levels"), "{g}");
    // and everything works again once the user stops
    host.recording.store(false, AtomicOrdering::SeqCst);
    let (t, err) = call(&c, "run", json!({"commands": "show tracks"})).await;
    assert!(!err, "{t}");
}

#[tokio::test(flavor = "multi_thread")]
async fn live_levels_report_the_loudest_peak_of_each_output() {
    let (_s, _srv, _host, c, _g, _turn) = with_turn("lv_live").await;
    let (t, err) = call(&c, "levels", json!({"source": "live", "seconds": 0.5})).await;
    assert!(!err, "{t}");
    assert!(t.starts_with("live, 0.5 s: master peak -1.9 dBFS, loudest momentary -14.0 LUFS"), "{t}");
    assert!(t.contains("kick -6.0") && t.contains("bass -12.0"), "{t}");
    let (t, err) = call(&c, "levels", json!({"source": "later"})).await;
    assert!(err && t == "source is render or live", "{t}");
}

#[tokio::test(flavor = "multi_thread")]
async fn levels_read_the_last_render_and_say_when_there_is_none() {
    let (s, _srv, _host, c, _g, _turn) = with_turn("lv_file").await;
    // no render yet: levels with no arguments would render the song first (the opt-in
    // levels_render_and_measure does that with the real renderer)
    let song = s.settings.songs().into_iter().find(|(n, _)| n == SONG).unwrap().1;
    assert!(!levels::has_render(&song, &s.settings));
    assert_eq!(levels::last_render_text(&song, &s.settings).unwrap_err(), "This song has no render yet. Send levels all, or levels with bars or a section (levels 9-16).");
    // the mix and a stems folder beside it
    a_render_of_two_sines(&s);
    assert!(levels::has_render(&song, &s.settings));
    let (t, err) = call(&c, "levels", json!({})).await;
    assert!(!err, "{t}");
    assert!(t.contains("master: peak -6.0 dBFS") && t.contains("bass: peak -12.0 dBFS"), "{t}");
    assert!(t.contains("no clipping") && t.contains("energy by band, %:") && t.contains("width 0%"), "{t}");
    // a clean sine is neither clipped nor squashed, though its peaks are only 3 dB over its average
    assert!(!t.contains("low crest: ") && !t.contains("clipping: "), "{t}");
    // a misnamed argument is refused, not dropped: bars in place of render would read the last
    // render, whatever bars it had
    let (t, err) = call(&c, "levels", json!({"bars": "25-32"})).await;
    assert!(err && t == "levels has no argument bars; it takes render, source, seconds.", "{t}");
    let (t, err) = call(&c, "status", json!({"verbose": true, "x": 1})).await;
    assert!(err && t == "status has no arguments verbose, x; it takes wait.", "{t}");
}

/// A render of the test song as `levels` finds it: the mix (a 1 kHz sine at -6 dBFS) and one stem
/// (bass, 80 Hz at -12 dBFS), two seconds each.
fn a_render_of_two_sines(s: &Scratch) {
    let renders = crate::project::Layout::of(&s.settings.songs().into_iter().find(|(n, _)| n == SONG).unwrap().1, &s.settings).renders;
    std::fs::create_dir_all(renders.join(format!("{SONG}_all_stems"))).unwrap();
    let wav = |p: PathBuf, amp: f32, f: f64| {
        let spec = hound::WavSpec { channels: 2, sample_rate: 48000, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(p, spec).unwrap();
        for i in 0..96000 {
            let v = (amp * (2.0 * std::f64::consts::PI * f * i as f64 / 48000.0).sin() as f32 * 8388607.0) as i32;
            w.write_sample(v).unwrap();
            w.write_sample(v).unwrap();
        }
        w.finalize().unwrap();
    };
    wav(renders.join(format!("{SONG}_all.wav")), 0.5, 1000.0);
    wav(renders.join(format!("{SONG}_all_stems")).join("bass.wav"), 0.25, 80.0);
}

/// `guide` and `levels` written as lines of a run answer as the tools do, each line under the
/// batch's line number. A tool that needs the editor fails the batch with the call to make.
#[tokio::test(flavor = "multi_thread")]
async fn guide_and_levels_as_lines_of_a_run_answer_as_the_tools_do() {
    let (s, _srv, _host, c, _g, _turn) = with_turn("in_batch").await;
    let (tool, err) = call(&c, "guide", json!({"topic": "tracks"})).await;
    assert!(!err, "{tool}");
    let (t, err) = call(&c, "run", json!({"commands": "guide tracks\ntrack add after_guide"})).await;
    assert!(!err && t.contains("ok: 2 commands") && t.contains("added after_guide"), "{t}");
    for line in tool.lines().filter(|l| !l.trim().is_empty()) {
        assert!(t.contains(line), "the batch lacks the guide line '{line}'");
    }
    let (index, _) = call(&c, "guide", json!({})).await;
    let (t, err) = call(&c, "run", json!({"commands": "guide"})).await;
    assert!(!err && t.contains(index.lines().next().unwrap()), "{t}");
    let (t, err) = call(&c, "run", json!({"commands": "guide nosuchtopic"})).await;
    assert!(err && t.contains("line 1 failed: guide nosuchtopic"), "{t}");

    // levels alone reads the last render, as the tool does
    a_render_of_two_sines(&s);
    let (tool, err) = call(&c, "levels", json!({})).await;
    assert!(!err, "{tool}");
    let (t, err) = call(&c, "run", json!({"commands": "levels\ntrack add after_levels"})).await;
    assert!(!err && t.contains("ok: 2 commands"), "{t}");
    for line in tool.lines().filter(|l| !l.trim().is_empty()) {
        assert!(t.contains(line), "the batch lacks the levels line '{line}'");
    }
    // what only the tool can do: the error is the tool call, and the lines before it stay done
    let (t, err) = call(&c, "run", json!({"commands": "track add before_live\nlevels source=live\ntrack add never"})).await;
    assert!(err && t.contains("line 2 failed: levels source=live"), "{t}");
    assert!(t.contains("levels is its own tool, not a command for run. Take this line out of the batch and call the levels tool with {\"source\": \"live\"}."), "{t}");
    let (t, err) = call(&c, "run", json!({"commands": "status"})).await;
    assert!(err && t.contains("call the status tool with no arguments"), "{t}");
    let (t, err) = call(&c, "run", json!({"commands": "levels 1-2 3-4"})).await;
    assert!(err && t.contains("levels: unexpected '3-4'") && t.contains("usage: levels [<bars>|<section>|all]"), "{t}");
    let (t, _) = call(&c, "run", json!({"commands": "track"})).await;
    assert!(t.contains("before_live") && !t.contains("never"), "{t}");
}

/// Opt-in: the agent asks for a render, with the real Rust renderer and the test riddim's plugins,
/// and reads the figures of the master and its tracks.
/// `cargo test --release -p music-editor-core mcp::tests::levels_render_and_measure -- --ignored`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "renders the test riddim with the real plugins"]
async fn levels_render_and_measure() {
    let s = Scratch::without_python_check("lv_render");
    let ss = Arc::new(Sessions::start(crate::session::model_settings(&s.settings, &s.file), crate::session::Audio::rust(&s.settings), None).unwrap());
    let (srv, _) = start_with(&s, ss, RUN_WAIT);
    let (c, _g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let (t, err) = call(&c, "levels", json!({"render": "1-2"})).await;
    assert!(!err, "{t}");
    assert!(!t.starts_with(in_batch::FIRST_RENDER), "{t}");
    assert!(t.contains("master: peak") && t.contains("LUFS") && t.contains("energy by band"), "{t}");
    // the same as a line of a run
    let (t, err) = call(&c, "run", json!({"commands": "levels 1-2"})).await;
    assert!(!err && t.contains("master: peak") && t.contains("ok: 1 command"), "{t}");
    assert!(t.lines().filter(|l| l.contains(": peak") || l.ends_with(": silent")).count() > 1, "tracks follow the master: {t}");
    c.cancel().await.unwrap();
}

/// `guide` gives a small index; `guide` with a topic gives that topic's file. Every topic the
/// index names answers, and an unknown one is an error that lists the topics.
#[tokio::test(flavor = "multi_thread")]
async fn the_guide_is_an_index_and_one_file_per_topic() {
    use crate::mcp::guide;
    let s = Scratch::new("guide_tree");
    let (srv, _) = start(&s);
    let (c, _g) = connect_as(&srv, "claude").await;
    let (index, err) = call(&c, "guide", json!({})).await;
    assert!(!err && index.starts_with("# Song agent guide"), "{}", &index[..80.min(index.len())]);
    assert!(index.chars().count() <= guide::INDEX_LIMIT, "the index has {} characters", index.chars().count());
    assert!(index.contains("`help <command>` prints the usage and examples") && index.contains("## Order of work"));
    let names = guide::listed(&index);
    assert!(names.len() >= 26 && names.contains(&"clips".to_string()), "{names:?}");
    for name in &names {
        let (t, err) = call(&c, "guide", json!({"topic": name})).await;
        assert!(!err, "{name}: {t}");
        let n = t.chars().count();
        assert!(n > 200 && n <= guide::TOPIC_LIMIT, "{name} has {n} characters");
        assert_ne!(t, index, "{name}");
    }
    // an empty topic is the index
    let (t, err) = call(&c, "guide", json!({"topic": " "})).await;
    assert!(!err && t == index);
    let (t, err) = call(&c, "guide", json!({"topic": "drums"})).await;
    assert!(err, "{t}");
    assert!(t.starts_with("No guide topic 'drums'. The topics are: "), "{t}");
    for name in &names {
        assert!(t.contains(name.as_str()), "the error lacks {name}: {t}");
    }
    c.cancel().await.unwrap();
}

/// The guide and the server's instructions tell the agent about the transport tools, `levels` and
/// the newer commands.
#[tokio::test(flavor = "multi_thread")]
async fn the_guide_covers_the_new_tools_and_commands() {
    let s = Scratch::new("guide_new");
    let (srv, _) = start(&s);
    let (c, _g) = connect_as(&srv, "codex").await;
    for (topic, words) in [
        ("levels", &["## Transport tools", "levels render=", "`source=live`", "`play`", "`seek`", "`loop`", "`record`"][..]),
        ("audio_clips", &["clip take", "clip warp"][..]),
        ("automation", &["automate clip"][..]),
        ("layers", &["track layer", "track arp"][..]),
        ("clips", &["consolidate"][..]),
        ("song", &["template new"][..]),
        ("effect_types", &["plate", "convolution", "vocoder", "spectrum"][..]),
        ("named_patterns", &["x@80p-40t7"][..]),
    ] {
        let (g, err) = call(&c, "guide", json!({"topic": topic})).await;
        assert!(!err, "{topic}: {g}");
        for word in words {
            assert!(g.contains(word), "the guide topic {topic} lacks {word}");
        }
    }
    let (ins, err) = call(&c, "guide", json!({"topic": "instructions"})).await;
    assert!(!err);
    for word in ["levels", "play, stop, seek, loop and record", "leave the transport to the user"] {
        assert!(ins.contains(word), "the instructions lack {word}");
    }
    c.cancel().await.unwrap();
}

/// One text reaches every agent, whatever the model and the client: the built-in agent has it as
/// its system message (`Direct::instructions`), the app's chat sends the same text with the first
/// prompt of a Claude or Codex session and marks the token, and a client that never had it gets
/// it with the result of its first tool call, once.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_instructions_reach_every_agent_once() {
    let s = Scratch::new("instructions");
    let (srv, _) = start(&s);
    let whole = crate::mcp::tools::instructions(&s.settings);
    assert!(whole.starts_with(crate::mcp::tools::INSTRUCTIONS) && whole.contains("## What you have") && whole.contains("# Song agent guide"));
    // the built-in agent, under any provider's name
    for name in ["openrouter", "ollama", "lmstudio", "claude", "codex"] {
        assert_eq!(srv.direct(name).instructions(), whole, "{name}");
    }
    // a client that was not told: its first result carries the text, whatever the tool
    for (agent, tool) in [("claude", "status"), ("codex", "guide"), ("some-other-client", "changes")] {
        let g = srv.tokens().issue(agent).unwrap();
        assert!(!g.is_told());
        let c = connect(&srv, &g, agent, &[]).await;
        assert_eq!(c.peer_info().unwrap().instructions.as_deref(), Some(crate::mcp::tools::POINTER), "{agent}");
        let (first, _) = call(&c, tool, json!({})).await;
        assert!(first.starts_with(crate::mcp::tools::WITH_RESULT), "{agent}: {}", &first[..80.min(first.len())]);
        assert!(first.contains(&whole), "{agent}: the first result lacks the instructions");
        assert!(first.len() > whole.len() + crate::mcp::tools::WITH_RESULT.len() + 2, "{agent}: the tool's own result is still there");
        assert!(g.is_told());
        let (second, _) = call(&c, tool, json!({})).await;
        assert!(!second.contains("## How music works"), "{agent}: sent twice");
        // asked for by name, it is the same text
        let (again, err) = call(&c, "guide", json!({"topic": "instructions"})).await;
        assert!(!err && again == whole, "{agent}");
        c.cancel().await.unwrap();
    }
    // a client whose first call asks for the text gets it once, not twice
    let g = srv.tokens().issue("claude").unwrap();
    let c = connect(&srv, &g, "agent-eval", &[]).await;
    let (first, err) = call(&c, "guide", json!({"topic": "instructions"})).await;
    assert!(!err && first == whole && g.is_told());
    let (second, _) = call(&c, "status", json!({})).await;
    assert!(!second.contains("## How music works"));
    c.cancel().await.unwrap();
    // a session the app's chat told with its prompt: no result carries the text
    let g = srv.tokens().issue("codex").unwrap();
    g.told();
    let c = connect(&srv, &g, "codex", &[]).await;
    let (first, _) = call(&c, "status", json!({})).await;
    assert!(!first.contains("## How music works") && !first.starts_with(crate::mcp::tools::WITH_RESULT), "{first}");
    c.cancel().await.unwrap();
}

// ------------------------------------------------------------------ project and library tools

/// A quiet mono WAV (about -30 dBFS) of 0.1 s.
fn quiet_wav(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let spec = hound::WavSpec { channels: 1, sample_rate: 48000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..4800 {
        w.write_sample(((i as f32 * 0.05).sin() * 1000.0) as i16).unwrap();
    }
    w.finalize().unwrap();
}

/// A Standard MIDI File with one note (middle C, one beat).
fn one_note_mid(path: &Path) {
    let track: [u8; 13] = [0x00, 0x90, 0x3C, 0x64, 0x83, 0x60, 0x80, 0x3C, 0x40, 0x00, 0xFF, 0x2F, 0x00];
    let mut v = b"MThd".to_vec();
    v.extend([0, 0, 0, 6, 0, 0, 0, 1, 0x01, 0xE0]);
    v.extend(b"MTrk");
    v.extend((track.len() as u32).to_be_bytes());
    v.extend(track);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, v).unwrap();
}

/// A turn is running, the projects folder is a repository, and the scratch song is saved as the
/// project `p1`, which is open.
async fn in_project(tag: &str) -> (Scratch, McpServer, Arc<FakeHost>, Client, Grant, TurnGuard) {
    let (s, srv, host, c, g, turn) = with_turn(tag).await;
    crate::project::init_repo(&s.settings.projects).unwrap();
    let (t, err) = call(&c, "save_as", json!({"name": "p1"})).await;
    assert!(!err, "{t}");
    (s, srv, host, c, g, turn)
}

fn open_file(host: &FakeHost) -> PathBuf {
    host.open.lock().unwrap().clone().unwrap()
}

fn song_text(host: &FakeHost) -> String {
    std::fs::read_to_string(open_file(host)).unwrap()
}

/// Every commands.log under the scratch folder, as one text.
fn all_logs(dir: &Path) -> String {
    fn walk(d: &Path, out: &mut String) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.file_name().is_some_and(|n| n == "commands.log") {
                out.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    let mut out = String::new();
    walk(dir, &mut out);
    out
}

fn first_hash_in(text: &str, after: &str) -> String {
    let rest = text.split(after).nth(1).unwrap_or_else(|| panic!("no '{after}' in: {text}"));
    rest.split(|c: char| !c.is_ascii_hexdigit()).next().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn gap_save_as_copies_inside_the_projects_folder_and_never_overwrites() {
    let (s, _srv, host, c, _g, _turn) = with_turn("gap_saveas").await;
    let proj = &s.settings.projects;
    // a bad name, a folder outside the projects folder, a way out through ..
    let (t, err) = call(&c, "save_as", json!({"name": "bad name"})).await;
    assert!(err && t.contains("Use letters, digits"), "{t}");
    std::fs::create_dir_all(s.dir.join("outside")).unwrap();
    let (t, err) = call(&c, "save_as", json!({"name": "x", "folder": s.dir.join("outside").to_string_lossy()})).await;
    assert!(err && t.contains("outside it"), "{t}");
    std::fs::create_dir_all(proj).unwrap();
    let (t, err) = call(&c, "save_as", json!({"name": "x", "folder": ".."})).await;
    assert!(err && t.contains("outside it"), "{t}");
    assert!(!s.dir.join("outside").join("x").exists() && !s.dir.join("x").exists());
    // a loose song cannot be renamed; save as makes the project
    let (t, err) = call(&c, "rename_project", json!({"name": "y"})).await;
    assert!(err && t.contains("Only a project folder can be renamed"), "{t}");
    let (t, err) = call(&c, "save_as", json!({"name": "copy_a"})).await;
    assert!(!err && t.starts_with("Saved as copy_a in "), "{t}");
    let copy = proj.join("copy_a").join("copy_a.song.toml");
    assert!(copy.is_file() && open_file(&host) == copy, "the copy is the open song");
    assert!(s.dir.join("songs").join(format!("{SONG}.song.toml")).is_file(), "the old song stays");
    // the copy's name is part of making it, not a hand edit the agent is told of
    assert!(std::fs::read_to_string(&copy).unwrap().contains("name = \"copy_a\""));
    let (t, err) = call(&c, "changes", json!({})).await;
    assert!(!err && !t.contains("song name"), "{t}");
    // an existing name is refused and the existing project is not touched
    let before = std::fs::read(&copy).unwrap();
    let (t, err) = call(&c, "save_as", json!({"name": "copy_a"})).await;
    assert!(err && t.contains("already exists"), "{t}");
    assert_eq!(std::fs::read(&copy).unwrap(), before);
    // a folder inside the projects folder is fine
    std::fs::create_dir_all(proj.join("sub")).unwrap();
    let (t, err) = call(&c, "save_as", json!({"name": "copy_s", "folder": "sub"})).await;
    assert!(!err, "{t}");
    assert!(proj.join("sub").join("copy_s").join("copy_s.song.toml").is_file());
    // rename: a free name works, a taken name and the same name do not overwrite
    let (t, err) = call(&c, "save_as", json!({"name": "copy_b"})).await;
    assert!(!err, "{t}");
    let (t, err) = call(&c, "rename_project", json!({"name": "copy_a"})).await;
    assert!(err && t.contains("already exists"), "{t}");
    assert!(proj.join("copy_a").join("copy_a.song.toml").is_file() && proj.join("copy_b").join("copy_b.song.toml").is_file());
    let (t, err) = call(&c, "rename_project", json!({"name": "copy_b"})).await;
    assert!(!err && t.contains("already named"), "{t}");
    let (t, err) = call(&c, "rename_project", json!({"name": "copy_c"})).await;
    assert!(!err && t.starts_with("Renamed copy_b to copy_c."), "{t}");
    assert!(!proj.join("copy_b").exists() && proj.join("copy_c").join("copy_c.song.toml").is_file());
    assert_eq!(open_file(&host), proj.join("copy_c").join("copy_c.song.toml"));
    // the user's playback is theirs: nothing switches the project under it
    host.playing.store(true, AtomicOrdering::SeqCst);
    for (tool, args) in [("save_as", json!({"name": "copy_d"})), ("rename_project", json!({"name": "copy_e"}))] {
        let (t, err) = call(&c, tool, args).await;
        assert!(err && t.contains("is playing"), "{tool}: {t}");
    }
    assert!(!proj.join("copy_d").exists() && proj.join("copy_c").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn gap_import_audio_reads_only_the_project_and_the_sample_folders() {
    let (s, _srv, host, c, _g, _turn) = in_project("gap_audio").await;
    let lib = s.dir.join("lib");
    quiet_wav(&lib.join("kick.wav"));
    quiet_wav(&s.dir.join("outside").join("secret.wav"));
    std::fs::write(lib.join("notes.txt"), "x").unwrap();
    let project = open_file(&host).parent().unwrap().to_path_buf();
    quiet_wav(&project.join("local.wav"));
    // outside: refused, with the rule said, and nothing is copied
    for p in [s.dir.join("outside").join("secret.wav"), lib.join("..").join("outside").join("secret.wav")] {
        let (t, err) = call(&c, "import_audio", json!({"files": [p.to_string_lossy()]})).await;
        assert!(err && t.contains("outside the project folder and the sample folders"), "{t}");
    }
    assert!(!project.join("samples").join("secret.wav").exists());
    // not audio, and not there
    let (t, err) = call(&c, "import_audio", json!({"files": [lib.join("notes.txt").to_string_lossy()]})).await;
    assert!(err && t.contains("is not a wav"), "{t}");
    let (t, err) = call(&c, "import_audio", json!({"files": [lib.join("none.wav").to_string_lossy()]})).await;
    assert!(err && t.contains("is not a file"), "{t}");
    let (t, err) = call(&c, "import_audio", json!({"files": []})).await;
    assert!(err && t.contains("takes files"), "{t}");
    // one bad file in a list stops the whole import
    let (t, err) = call(&c, "import_audio", json!({"files": [lib.join("kick.wav").to_string_lossy(), s.dir.join("outside").join("secret.wav").to_string_lossy()]})).await;
    assert!(err, "{t}");
    assert!(!project.join("samples").join("kick.wav").exists(), "nothing is copied when one file is refused");
    // a file in a sample folder, and a relative path inside the project
    let (t, err) = call(&c, "import_audio", json!({"files": [lib.join("kick.wav").to_string_lossy(), "local.wav"]})).await;
    assert!(!err && t.starts_with("Added 2 samples: kick, local."), "{t}");
    assert!(project.join("samples").join("kick.wav").is_file() && project.join("samples").join("local.wav").is_file());
    let text = song_text(&host);
    assert!(text.contains("[samples.kick]") && text.contains("[samples.local]"), "{text}");
    // a loose song takes no imports
    call(&c, "open_song", json!({"name": SONG})).await;
    let (t, err) = call(&c, "import_audio", json!({"files": [lib.join("kick.wav").to_string_lossy()]})).await;
    assert!(err && t.contains("Only a project folder takes imports"), "{t}");
}

#[tokio::test(flavor = "multi_thread")]
async fn gap_import_midi_adds_a_clip_as_the_agent_and_follows_the_same_rules() {
    let (s, _srv, host, c, _g, _turn) = in_project("gap_midi").await;
    let lib = s.dir.join("lib");
    one_note_mid(&lib.join("riff.mid"));
    one_note_mid(&s.dir.join("outside").join("far.mid"));
    std::fs::write(lib.join("riff.txt"), "x").unwrap();
    let (t, err) = call(&c, "run", json!({"commands": "track add lead\ntrack add plain\ntrack set lead instrument=synth"})).await;
    assert!(!err, "{t}");
    let before = song_text(&host);
    let (t, err) = call(&c, "import_midi", json!({"track": "lead", "path": s.dir.join("outside").join("far.mid").to_string_lossy()})).await;
    assert!(err && t.contains("outside the project folder and the sample folders"), "{t}");
    let (t, err) = call(&c, "import_midi", json!({"track": "lead", "path": lib.join("riff.txt").to_string_lossy()})).await;
    assert!(err && t.contains("is not a mid, midi file"), "{t}");
    let (t, err) = call(&c, "import_midi", json!({"track": "plain", "path": lib.join("riff.mid").to_string_lossy()})).await;
    assert!(err && t.contains("plain has no instrument"), "{t}");
    let (t, err) = call(&c, "import_midi", json!({"track": "nope", "path": lib.join("riff.mid").to_string_lossy()})).await;
    assert!(err && t.contains("There is no track nope"), "{t}");
    assert_eq!(song_text(&host), before, "a refused import changes nothing");
    let (t, err) = call(&c, "import_midi", json!({"track": "lead", "path": lib.join("riff.mid").to_string_lossy(), "at_bar": 3})).await;
    assert!(!err && t.contains("Added the notes of riff.mid to lead from bar 3."), "{t}");
    let after = song_text(&host);
    assert_ne!(after, before);
    assert!(after.matches("lead").count() > before.matches("lead").count(), "{after}");
    let log = all_logs(&s.dir);
    assert!(log.lines().any(|l| l.contains("agent:claude") && l.contains("clip")), "{log}");
    // one undo step takes it back
    let (t, err) = call(&c, "run", json!({"commands": "undo"})).await;
    assert!(!err, "{t}");
    assert_eq!(song_text(&host), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn gap_rescan_samples_waits_for_the_scan_and_reports_how_it_ended() {
    let (_s, _srv, host, c, _g, _turn) = with_turn("gap_scan").await;
    let (t, err) = call(&c, "rescan_samples", json!({})).await;
    assert!(!err && t.starts_with("Scanned the sample folders."), "{t}");
    assert!(matches!(host.samples_scan(), Scan::Done { ok: true, .. }));
    host.scan_fails.store(true, AtomicOrdering::SeqCst);
    let (t, err) = call(&c, "rescan_samples", json!({})).await;
    assert!(err && t.contains("The scan failed: library.py: no index folder"), "{t}");
    // a scan that is running is followed, not started twice
    host.scan_fails.store(false, AtomicOrdering::SeqCst);
    host.samples_rescan().unwrap();
    let (t, err) = call(&c, "rescan_samples", json!({})).await;
    assert!(!err && t.starts_with("Scanned"), "{t}");
}

const PLUGIN_SONG: &str = r#"[song]
name = "plug"
bpm = 120.0
key = "C minor"
bars = 4

[plugins.s1]
name = "Test sine"
id = "vst3:internal:sine"
format = "vst3"

[plugins.d1]
name = "Test delay"
id = "vst3:internal:delay"
format = "vst3"

[[tracks]]
name = "keys"
instrument = "s1"
fx = ["eq bell 2kHz -3dB", "plugin d1", "filter hp 300Hz bypass"]

[[tracks]]
name = "dry"
"#;

#[tokio::test(flavor = "multi_thread")]
async fn gap_plugin_presets_list_and_star_in_the_scratch_settings_only() {
    let real = settings_file();
    let real_before = std::fs::read(&real).ok();
    let (s, _srv, host, c, _g, _turn) = with_turn("gap_presets").await;
    std::fs::write(s.dir.join("songs").join("plug.song.toml"), PLUGIN_SONG).unwrap();
    let (t, err) = call(&c, "open_song", json!({"name": "plug"})).await;
    assert!(!err, "{t}");
    let (t, err) = call(&c, "plugin_presets", json!({"track": "keys"})).await;
    assert!(!err && t.starts_with("2 presets, 0 starred:") && t.contains("Pad/Warm") && t.contains("Lead"), "{t}");
    let (t, err) = call(&c, "plugin_favourite", json!({"track": "keys", "name": "Lead"})).await;
    assert!(!err && t.starts_with("Lead starred."), "{t}");
    let (t, _) = call(&c, "plugin_presets", json!({"track": "keys", "fx": "instrument"})).await;
    assert!(t.starts_with("2 presets, 1 starred:") && t.contains("Lead (starred)") && !t.contains("Pad/Warm (starred)"), "{t}");
    let kept = std::fs::read_to_string(&s.file).unwrap();
    assert!(kept.contains("preset_favourites") && kept.contains("Lead"), "{kept}");
    // the effect in place 2 is the delay: its own stars, none yet
    let (t, _) = call(&c, "plugin_presets", json!({"track": "keys", "fx": "2"})).await;
    assert!(t.starts_with("2 presets, 0 starred:"), "{t}");
    let (t, err) = call(&c, "plugin_favourite", json!({"track": "keys", "name": "Lead", "on": false})).await;
    assert!(!err && t.starts_with("Lead unstarred.") && t.contains("none"), "{t}");
    // refusals
    let (t, err) = call(&c, "plugin_favourite", json!({"track": "keys", "name": "Gone"})).await;
    assert!(err && t.contains("Gone is not a preset of that plugin"), "{t}");
    let (t, err) = call(&c, "plugin_presets", json!({"track": "keys", "fx": "1"})).await;
    assert!(err && t.contains("is not a plugin"), "{t}");
    let (t, err) = call(&c, "plugin_presets", json!({"track": "dry"})).await;
    assert!(err && t.contains("no plugin instrument"), "{t}");
    let (t, err) = call(&c, "plugin_presets", json!({"track": "nope"})).await;
    assert!(err, "{t}");
    host.presets.lock().unwrap().clear();
    let (t, err) = call(&c, "plugin_presets", json!({"track": "keys"})).await;
    assert!(!err && t.starts_with("No presets"), "{t}");
    assert_eq!(std::fs::read(&real).ok(), real_before, "the user's settings file is not touched");
}

#[tokio::test(flavor = "multi_thread")]
async fn gap_restore_version_saves_the_song_first_and_can_be_gone_back_from() {
    let (s, _srv, host, c, _g, _turn) = in_project("gap_restore").await;
    let old = song_text(&host);
    let (t, err) = call(&c, "run", json!({"commands": "track add lead"})).await;
    assert!(!err, "{t}");
    let edited = song_text(&host);
    assert_ne!(old, edited);
    let (list, err) = call(&c, "versions", json!({})).await;
    assert!(!err && list.contains("Copied from"), "{list}");
    let first = list.lines().last().unwrap().split_whitespace().next().unwrap().to_string();
    let n_before = list.lines().count();
    let (t, err) = call(&c, "restore_version", json!({"hash": "zzzzzzz"})).await;
    assert!(err, "{t}");
    assert_eq!(song_text(&host), edited, "a bad hash changes nothing");
    // restore: the song as it was goes into a version first
    let (t, err) = call(&c, "restore_version", json!({"hash": first})).await;
    assert!(!err && t.starts_with(&format!("Restored the version {first}.")), "{t}");
    assert_eq!(song_text(&host), old);
    let saved = first_hash_in(&t, "saved as version ");
    let (list, _) = call(&c, "versions", json!({})).await;
    assert!(list.contains("Saved before restoring the version from") && list.contains(&saved), "{list}");
    assert!(list.lines().count() >= n_before + 2, "a version before and one after:\n{list}");
    // go back to the song as it was, by the version that holds it
    let (t, err) = call(&c, "restore_version", json!({"hash": saved})).await;
    assert!(!err, "{t}");
    assert_eq!(song_text(&host), edited);
    // and the restore is one undo step
    call(&c, "restore_version", json!({"hash": first})).await;
    assert_eq!(song_text(&host), old);
    let (t, err) = call(&c, "run", json!({"commands": "undo"})).await;
    assert!(!err, "{t}");
    assert_eq!(song_text(&host), edited, "undo takes one restore back");
    let (list, _) = call(&c, "versions", json!({"limit": 1})).await;
    assert!(list.contains("the newest 1 shown"), "{list}");
    // logged as the agent, naming the change
    let log = all_logs(&s.dir);
    assert!(log.lines().any(|l| l.contains("agent:claude") && l.contains("restore version")), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn gap_open_backup_saves_a_version_first_and_is_one_undo_step() {
    let (s, _srv, host, c, _g, _turn) = in_project("gap_backup").await;
    let song = open_file(&host);
    let (t, _) = call(&c, "backups", json!({})).await;
    assert!(t.starts_with("No backups yet"), "{t}");
    let old = song_text(&host);
    crate::backups::keep(&song, 10).unwrap().expect("a backup");
    call(&c, "run", json!({"commands": "track add lead"})).await;
    let edited = song_text(&host);
    let (list, err) = call(&c, "backups", json!({})).await;
    assert!(!err && list.starts_with("1 backups, newest first:"), "{list}");
    let name = list.lines().nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    let (t, err) = call(&c, "open_backup", json!({"name": "nothing.toml"})).await;
    assert!(err && t.contains("not a backup of this song"), "{t}");
    assert_eq!(song_text(&host), edited);
    let (t, err) = call(&c, "open_backup", json!({"name": name})).await;
    assert!(!err && t.starts_with(&format!("Opened the backup {name}.")), "{t}");
    assert_eq!(song_text(&host), old);
    // the song as it was is a version, so it can be gone back to
    let saved = first_hash_in(&t, "saved as version ");
    let (list, _) = call(&c, "versions", json!({})).await;
    assert!(list.contains("Saved before opening the backup") && list.contains(&saved), "{list}");
    let (t, err) = call(&c, "restore_version", json!({"hash": saved})).await;
    assert!(!err, "{t}");
    assert_eq!(song_text(&host), edited);
    // one undo step
    call(&c, "open_backup", json!({"name": name})).await;
    assert_eq!(song_text(&host), old);
    let (t, err) = call(&c, "run", json!({"commands": "undo"})).await;
    assert!(!err, "{t}");
    assert_eq!(song_text(&host), edited);
    assert!(all_logs(&s.dir).lines().any(|l| l.contains("agent:claude") && l.contains("open backup")));
    // a loose song has no versions to hold the song: refused, nothing changes
    call(&c, "open_song", json!({"name": SONG})).await;
    let flat = open_file(&host);
    crate::backups::keep(&flat, 10).unwrap();
    call(&c, "run", json!({"commands": "track add lead"})).await;
    let edited = song_text(&host);
    let (list, _) = call(&c, "backups", json!({})).await;
    let name = list.lines().nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    let (t, err) = call(&c, "open_backup", json!({"name": name})).await;
    assert!(err && t.contains("This project has no versions."), "{t}");
    assert_eq!(song_text(&host), edited);
}

#[tokio::test(flavor = "multi_thread")]
async fn gap_tools_that_change_things_refuse_outside_a_turn_and_during_a_recording() {
    let s = Scratch::new("gap_refuse");
    let (srv, host) = start(&s);
    let (c, _g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let lib = s.dir.join("lib");
    quiet_wav(&lib.join("kick.wav"));
    let changing = [
        ("save_as", json!({"name": "n1"})),
        ("rename_project", json!({"name": "n2"})),
        ("import_audio", json!({"files": [lib.join("kick.wav").to_string_lossy()]})),
        ("import_midi", json!({"track": "bass", "path": lib.join("a.mid").to_string_lossy()})),
        ("rescan_samples", json!({})),
        ("plugin_favourite", json!({"track": "bass", "name": "x"})),
        ("open_backup", json!({"name": "x"})),
        ("restore_version", json!({"hash": "abc1234"})),
    ];
    let song_before = std::fs::read(open_file(&host)).unwrap();
    for (tool, args) in &changing {
        let (t, err) = call(&c, tool, args.clone()).await;
        assert!(err && t == format!("{tool} works only during your turn."), "{tool}: {t}");
    }
    assert!(!s.settings.projects.join("n1").exists() && host.samples_scan() == Scan::Idle);
    // the listing tools only read: no turn needed
    let (t, _) = call(&c, "backups", json!({})).await;
    assert!(t.starts_with("No backups"), "{t}");
    let (t, err) = call(&c, "versions", json!({})).await;
    assert!(err && t.contains("no versions"), "{t}");
    // the user is recording
    let _turn = srv.turn().enter();
    host.recording.store(true, AtomicOrdering::SeqCst);
    for (tool, args) in &changing {
        let (t, err) = call(&c, tool, args.clone()).await;
        assert!(err && t.starts_with("The user is recording."), "{tool}: {t}");
    }
    assert!(!s.settings.projects.join("n1").exists() && host.samples_scan() == Scan::Idle);
    assert_eq!(std::fs::read(open_file(&host)).unwrap(), song_before);
    // and nothing runs while the agent's own recording pass goes either
    host.recording.store(false, AtomicOrdering::SeqCst);
    host.set_may(true, true);
    let (t, err) = call(&c, "record", json!({"action": "start", "track": "bass"})).await;
    assert!(!err, "{t}");
    let (t, err) = call(&c, "save_as", json!({"name": "n1"})).await;
    assert!(err && t.contains("A recording is going"), "{t}");
    assert!(!s.settings.projects.join("n1").exists());
}

/// Point every sample of the scratch song at a tone made here: the song's own samples are not in
/// the repository, and a render without them has nothing to measure.
fn generated_samples(s: &Scratch) {
    let tone = s.dir.join("lib").join("tone.wav");
    let (rate, frames) = (48000u32, 48000u32 * 12);
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&[1, 0, 1, 0]); // PCM, mono
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&[2, 0, 16, 0]);
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(frames * 2).to_le_bytes());
    for i in 0..frames {
        let x = (std::f64::consts::TAU * 110.0 * i as f64 / rate as f64).sin();
        wav.extend_from_slice(&((x * 8000.0) as i16).to_le_bytes());
    }
    std::fs::write(&tone, wav).unwrap();
    let song = s.dir.join("songs").join(format!("{SONG}.song.toml"));
    let from = format!("from = {}", toml_path(&tone));
    let text = std::fs::read_to_string(&song).unwrap();
    let text: Vec<&str> = text.lines().map(|l| if l.starts_with("from = ") { from.as_str() } else { l }).collect();
    std::fs::write(&song, text.join("\n") + "\n").unwrap();
}

/// A batch that changes the sound of some bars ends with the problem lines of a render of those
/// bars, or one line when there are none. A batch that changes no sound, or that ends with its own
/// `levels` of those bars, gets no check; one that fails carries its bars to the next batch.
#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_changes_the_sound_is_measured() {
    let s = Scratch::new("after_batch");
    generated_samples(&s);
    // the app's own renderer, so the check needs no Python
    let ss = Arc::new(Sessions::start(crate::session::model_settings(&s.settings, &s.file), crate::session::Audio::rust(&s.settings), None).unwrap());
    let (srv, _host) = start_with(&s, ss, RUN_WAIT);
    let (c, _g) = connect_as(&srv, "claude").await;
    call(&c, "open_song", json!({"name": SONG})).await;
    let _turn = srv.turn().enter();
    // bass_a plays bars 7-8 in the clip at bar 7
    let (t, err) = call(&c, "run", json!({"commands": "clip set bass_a 7 gain=-2"})).await;
    assert!(!err, "{t}");
    let check = t.lines().find(|l| l.starts_with("measured bars 7-8, the bars that changed: ")).unwrap_or_else(|| panic!("{t}"));
    assert!(check.ends_with(": no problems found") || check.contains(" the worst first:"), "{t}");
    let shown = t.lines().filter(|l| l.starts_with("- ")).count();
    assert!(shown <= in_batch::AUTO_LINES, "{t}");
    // a fader and a list change no sound
    let (t, err) = call(&c, "run", json!({"commands": "track set bass_a vol=-4\ntrack"})).await;
    assert!(!err && !t.contains("measured bars"), "{t}");
    // a batch that measures its own change is not measured again
    let (t, err) = call(&c, "run", json!({"commands": "clip set bass_a 7 gain=-3\nlevels 7-8"})).await;
    assert!(!err && t.contains("master: peak") && !t.contains("measured bars"), "{t}");
    // a batch that stops keeps what it changed before the stop for the next batch
    let (t, err) = call(&c, "run", json!({"commands": "clip set bass_a 7 gain=-1\nclip set nosuchtrack 1 gain=-1"})).await;
    assert!(err && !t.contains("measured bars"), "{t}");
    let (t, err) = call(&c, "run", json!({"commands": "track"})).await;
    assert!(!err && t.contains("measured bars 7-8, the bars that changed: "), "{t}");
}
