//! The MCP server over real HTTP on a free port, with daw.py on a scratch copy of a song.
//! Needs the tools folder's venv Python (the same one the editor uses).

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

const SONG: &str = "mcp_scratch";

fn code() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn toml_path(p: &Path) -> String {
    format!("\"{}\"", p.display().to_string().replace('\\', "/"))
}

/// A folder with its own settings file, song folder and reports, and a copy of a test song.
struct Scratch {
    dir: PathBuf,
    settings: Settings,
    file: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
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
                "tools = {}\nsong_folders = [{}]\nreports = {}\n",
                toml_path(&real.tools),
                toml_path(&dir.join("songs")),
                toml_path(&dir.join("reports"))
            ),
        )
        .unwrap();
        let src = code.join("tools/music/songs/daw_test_riddim.song.toml");
        let text = std::fs::read_to_string(src).unwrap().replacen("name = \"daw_test_riddim\"", &format!("name = \"{SONG}\""), 1);
        std::fs::write(dir.join("songs").join(format!("{SONG}.song.toml")), text).unwrap();
        let settings = Settings::load_from(&file, &code).unwrap();
        assert!(settings.python().exists(), "no Python at {}", settings.python().display());
        Scratch { dir, settings, file }
    }

    fn log(&self) -> Vec<Vec<String>> {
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
struct FakeHost {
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
            rendering: false,
            error: String::new(),
        }
    }
}

fn start(s: &Scratch) -> (McpServer, Arc<FakeHost>) {
    let host = Arc::new(FakeHost { settings: s.settings.clone(), open: Mutex::new(None) });
    let mut cfg = McpConfig::new(s.settings.clone(), s.file.clone(), host.clone());
    cfg.port = 0;
    (McpServer::start(cfg).unwrap(), host)
}

type Client = RunningService<RoleClient, ClientConfig>;

async fn connect(srv: &McpServer, client_name: &str, headers: &[(&'static str, &str)]) -> Client {
    let mut h = HashMap::new();
    for (k, v) in headers {
        h.insert(http::HeaderName::from_static(k), http::HeaderValue::from_str(v).unwrap());
    }
    let t = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(srv.url()).auth_header(srv.token()).custom_headers(h),
    );
    ClientConfig::new(ClientCapabilities::default(), rmcp::model::Implementation::new(client_name, "1.0"))
        .serve(t)
        .await
        .expect("connect")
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

async fn post_init(url: &str, auth: Option<&str>) -> u16 {
    let mut r = reqwest::Client::new()
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(INIT);
    if let Some(a) = auth {
        r = r.header("Authorization", a);
    }
    r.send().await.unwrap().status().as_u16()
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_or_wrong_token_is_refused() {
    let s = Scratch::new("token");
    let (srv, _) = start(&s);
    assert_eq!(srv.token().len(), 64);
    assert_eq!(post_init(&srv.url(), None).await, 401);
    assert_eq!(post_init(&srv.url(), Some("Bearer nope")).await, 401);
    let wrong: String = srv.token().chars().rev().collect();
    assert_eq!(post_init(&srv.url(), Some(&format!("Bearer {wrong}"))).await, 401);
    assert_eq!(post_init(&srv.url(), Some(srv.token())).await, 401, "the token without Bearer");
    assert_eq!(post_init(&srv.url(), Some(&format!("Bearer {}", srv.token()))).await, 200);
    // a second run of the app gets another token
    let (other, _) = start(&s);
    assert_ne!(other.token(), srv.token());
    assert_eq!(post_init(&other.url(), Some(&format!("Bearer {}", srv.token()))).await, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_the_tools_with_instructions() {
    let s = Scratch::new("list");
    let (srv, _) = start(&s);
    assert!(srv.url().starts_with("http://127.0.0.1:") && srv.url().ends_with("/mcp"));
    let c = connect(&srv, "claude-code", &[]).await;
    let info = c.peer_info().unwrap();
    assert_eq!(info.server_info.as_ref().unwrap().name, "music-editor");
    assert!(info.instructions.as_deref().unwrap().contains("Call guide once"));
    let mut names: Vec<String> = c.list_all_tools().await.unwrap().into_iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(names, ["changes", "guide", "open_song", "picks", "run", "status"]);
    let (g, err) = call(&c, "guide", json!({})).await;
    assert!(!err && g.starts_with("# Music creator app: commands"), "{}", &g[..80.min(g.len())]);
    c.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn open_song_lists_and_opens() {
    let s = Scratch::new("open");
    let (srv, host) = start(&s);
    let c = connect(&srv, "claude-code", &[]).await;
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
    let c = connect(&srv, "claude-code", &[]).await;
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
    // a failing line comes back as a tool error with daw.py's own words
    let (t, err) = call(&c, "run", json!({"commands": "track set mcp_a vol=99"})).await;
    assert!(err && t.contains("line 1 failed"), "{t}");
    assert_eq!(s.log().last().unwrap()[1], "agent:claude");
    // the chat side can name the agent; Codex's client name gives codex
    let x = connect(&srv, "some-client", &[("x-agent-name", "Codex")]).await;
    call(&x, "run", json!({"commands": "track add mcp_b"})).await;
    let cx = connect(&srv, "codex-mcp-client", &[]).await;
    call(&cx, "run", json!({"commands": "track add mcp_c"})).await;
    let other = connect(&srv, "Zed Agent", &[]).await;
    call(&other, "run", json!({"commands": "track add mcp_d"})).await;
    let who: Vec<String> = s.log().iter().rev().take(3).map(|r| r[1].clone()).collect();
    assert_eq!(who, ["agent:zed-agent", "agent:codex", "agent:codex"]);
    for k in [c, x, cx, other] {
        k.cancel().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn inbox_text_comes_back_once() {
    let s = Scratch::new("inbox");
    let (srv, _) = start(&s);
    let c = connect(&srv, "claude-code", &[]).await;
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
    let c = connect(&srv, "claude-code", &[]).await;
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
