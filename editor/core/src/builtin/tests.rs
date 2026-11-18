//! The built-in agent against a stand-in OpenAI-compatible server on 127.0.0.1, written here: no
//! network, no real provider. The tool calls run on the MCP tests' scratch song with the real song
//! sessions (they need the tools folder's venv Python, as the MCP tests do).

use super::*;
use crate::mcp::tests::{start, Scratch, SONG};
use crate::spend::{self, Ledger};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// One answer of the stand-in server.
#[derive(Clone)]
enum Reply {
    /// A streamed answer: these `data:` objects, then `[DONE]`.
    Stream(Vec<Value>),
    /// The first pieces of a stream, then nothing more until the client goes away.
    Hang(Vec<Value>),
    /// An HTTP error with this body.
    Status(u16, &'static str),
    /// A plain JSON answer (`/models`, `/key`).
    Json(Value),
}

/// A request the server got: the head (lower case) and the JSON body.
#[derive(Clone, Debug)]
struct Got {
    head: String,
    body: Value,
}

struct Mock {
    base: String,
    got: Arc<Mutex<Vec<Got>>>,
}

impl Mock {
    fn got(&self) -> Vec<Got> {
        self.got.lock().unwrap().clone()
    }
}

/// Serve `replies` in order, one per request; the last one repeats.
async fn mock(replies: Vec<Reply>) -> Mock {
    let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
    let got = Arc::new(Mutex::new(vec![]));
    let g = got.clone();
    tokio::spawn(async move {
        let mut n = 0usize;
        loop {
            let Ok((mut s, _)) = l.accept().await else { return };
            let reply = replies[n.min(replies.len() - 1)].clone();
            n += 1;
            let g = g.clone();
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut tmp = [0u8; 8192];
                let head_end = loop {
                    let k = s.read(&mut tmp).await.unwrap_or(0);
                    if k == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..k]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
                let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                while buf.len() < head_end + len {
                    let k = s.read(&mut tmp).await.unwrap_or(0);
                    if k == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..k]);
                }
                let body = serde_json::from_slice(&buf[head_end..]).unwrap_or(Value::Null);
                g.lock().unwrap().push(Got { head, body });
                let sse = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                match reply {
                    Reply::Stream(parts) => {
                        let mut out = sse.to_string();
                        for p in parts {
                            out.push_str(&format!("data: {p}\n\n"));
                        }
                        out.push_str("data: [DONE]\n\n");
                        let _ = s.write_all(out.as_bytes()).await;
                    }
                    Reply::Hang(parts) => {
                        let mut out = sse.to_string();
                        for p in parts {
                            out.push_str(&format!("data: {p}\n\n"));
                        }
                        let _ = s.write_all(out.as_bytes()).await;
                        let _ = s.flush().await;
                        // until the client closes the connection
                        let _ = s.read(&mut tmp).await;
                    }
                    Reply::Status(code, body) => {
                        let out = format!("HTTP/1.1 {code} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = s.write_all(out.as_bytes()).await;
                    }
                    Reply::Json(v) => {
                        let body = v.to_string();
                        let out = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = s.write_all(out.as_bytes()).await;
                    }
                }
                let _ = s.shutdown().await;
            });
        }
    });
    Mock { base, got }
}

fn text(t: &str) -> Value {
    json!({ "choices": [{ "index": 0, "delta": { "content": t } }] })
}

fn call(i: usize, id: &str, name: &str, args: &str) -> Value {
    json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [{ "index": i, "id": id, "type": "function", "function": { "name": name, "arguments": args } }] } }] })
}

/// More of a tool call's arguments, with no id or name (how providers stream them).
fn more_args(i: usize, args: &str) -> Value {
    json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [{ "index": i, "function": { "arguments": args } }] } }] })
}

fn usage(cost: f64) -> Value {
    json!({ "choices": [], "usage": { "prompt_tokens": 10, "completion_tokens": 5, "cost": cost } })
}

/// What the chat would get: the events, and the spend in a ledger of its own.
struct Rec {
    events: Mutex<Vec<Event>>,
    ledger: Ledger,
    limit: Option<f64>,
    /// Stop when the first text arrives.
    stop_on_text: Option<CancellationToken>,
    dir: std::path::PathBuf,
}

impl Rec {
    fn new(tag: &str) -> Rec {
        let f = std::env::temp_dir().join(format!("music-builtin-{tag}-{}", std::process::id())).join("spend.json");
        let _ = std::fs::remove_dir_all(f.parent().unwrap());
        Rec { events: Mutex::new(vec![]), ledger: Ledger::new(&f), limit: None, stop_on_text: None, dir: f.parent().unwrap().to_path_buf() }
    }

    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    fn text(&self) -> String {
        self.events().iter().filter_map(|e| if let Event::Text(t) = e { Some(t.clone()) } else { None }).collect()
    }
}

impl Hooks for Rec {
    fn event(&self, e: Event) {
        if let (Event::Text(_), Some(c)) = (&e, &self.stop_on_text) {
            c.cancel();
        }
        self.events.lock().unwrap().push(e);
    }
    fn cost(&self, usd: f64) -> Option<String> {
        let spent = self.ledger.add("openrouter", &spend::today(), usd).unwrap();
        spend::reached(spent, self.limit).then(|| spend::limit_line(self.limit.unwrap()))
    }
}

impl Drop for Rec {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn cfg(p: Provider, base: &str) -> Config {
    let mut c = Config::new(p, "test-model", None);
    c.base = base.to_string();
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn a_streamed_text_turn() {
    let s = Scratch::new("bi_text");
    let (srv, _) = start(&s);
    let d = srv.direct("ollama");
    let m = mock(vec![Reply::Stream(vec![text("Hel"), text("lo."), usage(0.0)])]).await;
    let rec = Rec::new("text");
    let r = turn(&cfg(Provider::Ollama, &m.base), vec![json!({"role": "user", "content": "before"})], "hi", &d, &rec, &CancellationToken::new()).await;
    assert_eq!(r, Ok(End::Done));
    assert_eq!(rec.events(), vec![Event::Text("Hel".into()), Event::Text("lo.".into())]);
    let got = m.got();
    assert_eq!(got.len(), 1);
    assert!(got[0].head.starts_with("post /v1/chat/completions"), "{}", got[0].head);
    assert!(!got[0].head.contains("authorization"), "a local server gets no key");
    let b = &got[0].body;
    assert_eq!(b["model"], "test-model");
    assert_eq!(b["stream"], true);
    assert!(b.get("usage").is_none(), "only OpenRouter is asked for its cost");
    // the system message is the server's instructions and the guide's index
    let sys = b["messages"][0]["content"].as_str().unwrap();
    assert_eq!(b["messages"][0]["role"], "system");
    let guide = crate::mcp::guide::index(&s.settings);
    assert!(guide.starts_with("# Song agent guide") && guide.chars().count() <= crate::mcp::guide::INDEX_LIMIT);
    assert!(sys.contains("## How music works") && sys.contains("## What you have") && sys.ends_with(guide.trim_end()));
    assert_eq!(b["messages"][1]["content"], "before");
    assert_eq!(b["messages"][2], json!({"role": "user", "content": "hi"}));
    // the tools are the MCP server's own list
    let names: Vec<&str> = b["tools"].as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap()).collect();
    let listed: Vec<String> = d.list().into_iter().map(|(n, _, _)| n).collect();
    assert_eq!(names, listed);
    assert_eq!(names, ["open_song", "run", "changes", "picks", "status", "guide", "play", "stop", "seek", "loop", "record", "levels", "save_as", "rename_project", "import_audio", "import_midi", "rescan_samples", "plugin_presets", "plugin_favourite", "backups", "open_backup", "versions", "restore_version", "save_file"]);
    // the agent has no tool that changes the settings, the plugin folders or the block list
    assert!(names.iter().all(|n| !["setting", "folder", "block"].iter().any(|w| n.contains(w))), "{names:?}");
    assert_eq!(b["tools"][1]["function"]["parameters"]["required"], json!(["commands"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_round_runs_a_real_command_as_the_agent() {
    let s = Scratch::new("bi_tool");
    let (srv, _) = start(&s);
    let d = srv.direct("ollama");
    let m = mock(vec![
        Reply::Stream(vec![
            text("Adding a track."),
            call(0, "c1", "open_song", &format!("{{\"name\":\"{SONG}\"}}")),
            call(1, "c2", "run", "{\"commands\":\"track add"),
            more_args(1, " bi_a vol=-3\"}"),
        ]),
        Reply::Stream(vec![text("Done.")]),
    ])
    .await;
    let rec = Rec::new("tool");
    let r = turn(&cfg(Provider::Ollama, &m.base), vec![], "add a track", &d, &rec, &CancellationToken::new()).await;
    assert_eq!(r, Ok(End::Done), "{:?}", rec.events());
    // the song changed, and the changes log names the agent
    let log = s.log();
    let mine: Vec<_> = log.iter().filter(|r| r.get(3).is_some_and(|c| c.contains("bi_a"))).collect();
    assert_eq!(mine.len(), 1, "{log:?}");
    assert_eq!(mine[0][1..], ["agent:ollama", "ok", "track add bi_a vol=-3"]);
    let song = std::fs::read_to_string(s.dir.join("songs").join(format!("{SONG}.song.toml"))).unwrap();
    assert!(song.contains("bi_a"), "the song file has the new track");
    // the chat's lines
    let ev = rec.events();
    assert!(ev.contains(&Event::Tool { id: "0-c1".into(), line: "open song".into(), status: "pending".into(), detail: String::new() }), "{ev:?}");
    assert!(ev.contains(&Event::Tool { id: "0-c2".into(), line: "1 command".into(), status: "pending".into(), detail: String::new() }), "{ev:?}");
    assert!(ev.contains(&Event::Tool { id: "0-c2".into(), line: String::new(), status: "completed".into(), detail: String::new() }), "{ev:?}");
    assert_eq!(rec.text(), "Adding a track.Done.");
    // the second request carries the calls and their results
    let got = m.got();
    assert_eq!(got.len(), 2);
    let msgs = got[1].body["messages"].as_array().unwrap();
    let asked = &msgs[msgs.len() - 3];
    assert_eq!(asked["role"], "assistant");
    assert_eq!(asked["tool_calls"][1]["function"]["arguments"], "{\"commands\":\"track add bi_a vol=-3\"}");
    assert_eq!(msgs[msgs.len() - 2]["tool_call_id"], "c1");
    assert_eq!(msgs[msgs.len() - 1]["tool_call_id"], "c2");
    assert!(msgs[msgs.len() - 1]["content"].as_str().unwrap().contains("ok: 1 command"), "{:?}", msgs[msgs.len() - 1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_mid_stream_ends_the_turn() {
    let s = Scratch::new("bi_stop");
    let (srv, _) = start(&s);
    let d = srv.direct("lmstudio");
    let m = mock(vec![Reply::Hang(vec![text("Working on")])]).await;
    let stop = CancellationToken::new();
    let mut rec = Rec::new("stop");
    rec.stop_on_text = Some(stop.clone());
    let r = turn(&cfg(Provider::LmStudio, &m.base), vec![], "go", &d, &rec, &stop).await;
    assert_eq!(r, Ok(End::Stopped));
    assert_eq!(rec.events(), vec![Event::Text("Working on".into())]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tool_round_cap_ends_the_turn() {
    let s = Scratch::new("bi_cap");
    let (srv, _) = start(&s);
    let d = srv.direct("ollama");
    let m = mock(vec![Reply::Stream(vec![call(0, "c", "status", "{}")])]).await;
    let rec = Rec::new("cap");
    let mut c = cfg(Provider::Ollama, &m.base);
    c.max_rounds = 3;
    let r = turn(&c, vec![], "loop", &d, &rec, &CancellationToken::new()).await;
    assert_eq!(r, Err("Stopped after 3 tool rounds.".into()));
    assert_eq!(m.got().len(), 3);
    let done = rec.events().iter().filter(|e| matches!(e, Event::Tool { status, .. } if status == "completed")).count();
    assert_eq!(done, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_key_is_one_line() {
    let s = Scratch::new("bi_key");
    let (srv, _) = start(&s);
    let d = srv.direct("openrouter");
    let m = mock(vec![Reply::Status(401, r#"{"error":{"message":"No auth credentials found","code":401}}"#)]).await;
    let rec = Rec::new("key");
    let mut c = cfg(Provider::OpenRouter, &m.base);
    c.key = Some("sk-or-test-refused".into());
    let r = turn(&c, vec![], "hi", &d, &rec, &CancellationToken::new()).await;
    assert_eq!(r, Err("Key refused.".into()));
    let ch = check(&c).await;
    assert_eq!((ch.ok, ch.line.as_str()), (false, "Key refused."));
    let got = m.got();
    assert!(got[0].head.contains("authorization: bearer sk-or-test-refused"));
    assert_eq!(got[0].body["usage"], json!({"include": true}), "OpenRouter is asked for its cost");
    assert!(got[1].head.starts_with("get /v1/key"), "{}", got[1].head);
    // no key at all
    c.key = None;
    assert_eq!(turn(&c, vec![], "hi", &d, &rec, &CancellationToken::new()).await, Err("Add an API key.".into()));
    assert_eq!(check(&c).await.line, "Add an API key.");
    assert_eq!(m.got().len(), 2, "nothing is sent without a key");
    // the key is never in the config's debug text
    let mut c2 = c.clone();
    c2.key = Some("sk-or-secret".into());
    assert!(!format!("{c2:?}").contains("sk-or-secret"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_limit_refuses_the_batch_with_cost_from_usage() {
    let s = Scratch::new("bi_limit");
    let (srv, _) = start(&s);
    let d = srv.direct("openrouter");
    let m = mock(vec![Reply::Stream(vec![
        call(0, "c1", "open_song", &format!("{{\"name\":\"{SONG}\"}}")),
        call(1, "c2", "run", "{\"commands\":\"track add bi_over\"}"),
        usage(0.6),
    ])])
    .await;
    let mut rec = Rec::new("limit");
    rec.limit = Some(0.5);
    let mut c = cfg(Provider::OpenRouter, &m.base);
    c.key = Some("sk-or-test".into());
    let r = turn(&c, vec![], "add", &d, &rec, &CancellationToken::new()).await;
    assert_eq!(r, Err("Today's limit of $0.50 is reached.".into()));
    assert!((rec.ledger.spent("openrouter", &spend::today()) - 0.6).abs() < 1e-9);
    assert!(!s.log().iter().any(|r| r.get(3).is_some_and(|c| c.contains("bi_over"))), "the refused batch ran no line");
    let ev = rec.events();
    assert!(
        ev.contains(&Event::Tool { id: "0-c2".into(), line: String::new(), status: "failed".into(), detail: "Today's limit of $0.50 is reached.".into() }),
        "{ev:?}"
    );
    assert_eq!(m.got().len(), 1, "no request after the limit");
    assert_eq!(srv.halt().reason().as_deref(), Some("Today's limit of $0.50 is reached."));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_that_is_not_running() {
    let s = Scratch::new("bi_down");
    let (srv, _) = start(&s);
    let d = srv.direct("ollama");
    // a port nothing listens on
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}/v1");
    let rec = Rec::new("down");
    let r = turn(&cfg(Provider::Ollama, &base), vec![], "hi", &d, &rec, &CancellationToken::new()).await;
    assert_eq!(r, Err("Ollama is not running.".into()));
    assert_eq!(check(&cfg(Provider::Ollama, &base)).await.line, "Ollama is not running.");
    assert_eq!(check(&cfg(Provider::LmStudio, &base)).await.line, "LM Studio is not running.");
    assert_eq!(check(&cfg(Provider::OpenRouter, &base)).await.line, "Add an API key.");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_lists_local_models() {
    let m = mock(vec![Reply::Json(json!({"object": "list", "data": [{"id": "qwen2.5:7b"}, {"id": "llama3.1:8b"}]}))]).await;
    let ch = check(&cfg(Provider::Ollama, &m.base)).await;
    assert_eq!(ch, Check { ok: true, line: String::new(), models: vec!["llama3.1:8b".into(), "qwen2.5:7b".into()] });
    assert!(m.got()[0].head.starts_with("get /v1/models"));
    let empty = mock(vec![Reply::Json(json!({"object": "list", "data": []}))]).await;
    assert_eq!(check(&cfg(Provider::Ollama, &empty.base)).await.line, "No models. Pull one in Ollama.");
    assert_eq!(check(&cfg(Provider::LmStudio, &empty.base)).await.line, "No models. Load one in LM Studio.");
}

#[test]
fn providers_lines_and_tool_lines() {
    assert_eq!(PROVIDERS.map(|p| p.id()), ["openrouter", "ollama", "lmstudio"]);
    assert_eq!(Provider::parse("lmstudio"), Some(Provider::LmStudio));
    assert_eq!(Provider::Ollama.base(), "http://127.0.0.1:11434/v1");
    assert_eq!(Provider::LmStudio.base(), "http://127.0.0.1:1234/v1");
    assert_eq!(Provider::OpenRouter.base(), "https://openrouter.ai/api/v1");
    assert_eq!(Provider::OpenRouter.not_running(), "Can't reach OpenRouter.");
    assert_eq!(tool_line("run", &json!({"commands": "# c\ntrack add a\n\ntrack add b"})), "2 commands");
    assert_eq!(tool_line("open_song", &json!({})), "open song");
    assert_eq!(status_error(Provider::Ollama, 404, r#"{"error":{"message":"model \"x\" not found, try pulling it first"}}"#), "Ollama: model \"x\" not found, try pulling it first");
    assert_eq!(status_error(Provider::OpenRouter, 403, ""), "Key refused.");
    assert_eq!(status_error(Provider::LmStudio, 500, ""), "LM Studio answered 500.");
    assert_eq!(history(&[(true, "a".into()), (false, "b".into()), (false, " ".into())]), vec![json!({"role":"user","content":"a"}), json!({"role":"assistant","content":"b"})]);
}
