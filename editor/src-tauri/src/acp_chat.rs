//! The chat thread with the agent (docs/app_shell.md part 5): which agent, its state, the open
//! thread and its turns, threads saved per song, and the sign-in terminal. The web UI
//! (src/chat.ts) draws what this sends on the `chat` and `term` events.

use crate::acp::{self, Cmd, Conn, Event, Kind, PermOption};
use crate::acp_mcp;
use crate::acp_term::{Term, TermEvent};
use editor_core::settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, State};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Item {
    User { text: String },
    Agent { text: String },
    Tool { id: String, line: String, status: String },
    Permission { id: u64, title: String, options: Vec<Opt>, answer: Option<String> },
    Error { text: String },
    Stopped,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Opt {
    pub id: String,
    pub name: String,
    pub kind: String,
}

impl From<PermOption> for Opt {
    fn from(o: PermOption) -> Opt {
        Opt { id: o.id, name: o.name, kind: o.kind }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub song: String,
    pub agent: Kind,
    /// The agent's own session id, to load the session again later.
    pub session: Option<String>,
    pub created: u64,
    pub items: Vec<Item>,
}

/// `connecting`, `connected`, `signin`, `missing` or `stopped`, and the line the chat shows.
#[derive(Clone, Debug, Serialize, Default)]
struct Status {
    state: String,
    line: String,
}

struct Inner {
    settings: Option<Settings>,
    agent: Kind,
    conn: Option<Arc<Conn>>,
    /// Bumped each time a connection starts, so a late event from an old one is ignored.
    gen: u64,
    status: Status,
    song: String,
    thread: Option<Thread>,
    /// Sessions the current connection has open (made or loaded).
    live: HashSet<String>,
    working: bool,
    queued: Vec<String>,
    term: Option<Term>,
}

pub struct Chat(Arc<Mutex<Inner>>);

static APP: OnceLock<AppHandle> = OnceLock::new();

fn emit(kind: &str, v: Value) {
    if let Some(a) = APP.get() {
        let _ = a.emit(kind, v);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `%APPDATA%\music-editor\chats`: next to settings.toml. The threads of songs that aren't in a
/// project folder go here.
pub fn chats_root() -> PathBuf {
    editor_core::settings::settings_file().with_file_name("chats")
}

/// Song name -> project folder, for the projects opened in this run (src/projects.rs).
static PROJECT_CHATS: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());

/// The threads of song `name` go in `<folder>\chats` (docs/app_shell.md part 2).
pub fn chats_in_project(name: &str, folder: &std::path::Path) {
    let mut m = PROJECT_CHATS.lock().unwrap();
    m.retain(|(n, _)| n != name);
    m.push((name.to_string(), folder.to_path_buf()));
}

/// A project's threads are in its folder; other songs have one folder each under `root`.
pub fn chats_folder(root: &std::path::Path, song: &str) -> PathBuf {
    if let Some((_, f)) = PROJECT_CHATS.lock().unwrap().iter().find(|(n, _)| n == song) {
        return f.join("chats");
    }
    let safe: String = song.chars().map(|c| if c.is_alphanumeric() || "-_. ".contains(c) { c } else { '_' }).collect();
    root.join(safe.trim())
}

fn save_in(root: &std::path::Path, t: &Thread) {
    let dir = chats_folder(root, &t.song);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let tmp = dir.join(format!("{}.json.tmp", t.id));
    if let Ok(s) = serde_json::to_string_pretty(t) {
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(format!("{}.json", t.id)));
        }
    }
}

fn save(t: &Thread) {
    save_in(&chats_root(), t)
}

/// The newest saved thread of a song.
pub fn latest_in(root: &std::path::Path, song: &str) -> Option<Thread> {
    let mut all: Vec<Thread> = std::fs::read_dir(chats_folder(root, song))
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    all.sort_by_key(|t: &Thread| (t.created, t.id.clone()));
    all.pop()
}

pub fn latest(song: &str) -> Option<Thread> {
    latest_in(&chats_root(), song)
}

fn new_thread(song: &str, agent: Kind) -> Thread {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = now();
    Thread { id: format!("{t}-{n}"), song: song.into(), agent, session: None, created: t, items: vec![] }
}

/// Fold one agent event into the thread. Returns the index of the item that changed.
pub fn apply(items: &mut Vec<Item>, e: &Event) -> Option<usize> {
    match e {
        Event::Text { text, .. } => {
            if let Some(Item::Agent { text: t }) = items.last_mut() {
                t.push_str(text);
            } else {
                items.push(Item::Agent { text: text.clone() });
            }
            Some(items.len() - 1)
        }
        Event::Tool { id, line, status, .. } => {
            if let Some(i) = items.iter().rposition(|x| matches!(x, Item::Tool { id: d, .. } if d == id)) {
                if let Item::Tool { line: l, status: s, .. } = &mut items[i] {
                    if !line.is_empty() {
                        *l = line.clone();
                    }
                    if !status.is_empty() {
                        *s = status.clone();
                    }
                }
                Some(i)
            } else if !line.is_empty() {
                items.push(Item::Tool { id: id.clone(), line: line.clone(), status: status.clone() });
                Some(items.len() - 1)
            } else {
                None
            }
        }
        Event::Permission { id, title, options, .. } => {
            items.push(Item::Permission {
                id: *id,
                title: title.clone(),
                options: options.iter().cloned().map(Opt::from).collect(),
                answer: None,
            });
            Some(items.len() - 1)
        }
        Event::Exited { .. } => None,
    }
}

impl Chat {
    pub fn new(settings: Option<Settings>) -> Chat {
        Chat(Arc::new(Mutex::new(Inner {
            settings,
            agent: Kind::Claude,
            conn: None,
            gen: 0,
            status: Status { state: "stopped".into(), line: String::new() },
            song: String::new(),
            thread: None,
            live: HashSet::new(),
            working: false,
            queued: vec![],
            term: None,
        })))
    }

    pub fn set_app(app: AppHandle) {
        let _ = APP.set(app);
    }

    fn state_json(i: &Inner) -> Value {
        json!({
            "agent": i.agent.id(),
            "name": i.agent.name(),
            "status": i.status,
            "working": i.working,
            "term": i.term.is_some(),
            "thread": i.thread,
        })
    }

    fn push_state(&self) {
        let v = Self::state_json(&self.0.lock().unwrap());
        emit("chat", json!({ "kind": "state", "state": v }));
    }

    fn set_status(&self, state: &str, line: String) {
        self.0.lock().unwrap().status = Status { state: state.into(), line };
        self.push_state();
    }

    /// Change items of the open thread and send the changed ones to the UI.
    fn edit(&self, f: impl FnOnce(&mut Thread) -> Vec<usize>, store: bool) {
        let mut i = self.0.lock().unwrap();
        let Some(t) = i.thread.as_mut() else { return };
        let changed = f(t);
        for n in changed {
            if let Some(it) = t.items.get(n) {
                emit("chat", json!({ "kind": "item", "thread": t.id, "i": n, "item": it }));
            }
        }
        if store {
            save(t);
        }
    }

    /// Start the picked agent's adapter, in the background.
    fn connect(&self) {
        let (kind, agents, cwd, gen) = {
            let mut i = self.0.lock().unwrap();
            if i.conn.is_some() || i.status.state == "connecting" {
                return;
            }
            let Some(s) = &i.settings else {
                drop(i);
                return self.set_status("missing", "No settings file.".into());
            };
            let (agents, cwd) = (s.tools.join("agents"), s.code.clone());
            i.gen += 1;
            i.status = Status { state: "connecting".into(), line: String::new() };
            (i.agent, agents, cwd, i.gen)
        };
        self.push_state();
        let me = Chat(self.0.clone());
        std::thread::spawn(move || {
            let mut launch = match acp::find(kind, &agents) {
                Ok(l) => l,
                Err(m) => return me.set_status("missing", m.line(kind)),
            };
            if let (Kind::Codex, Some(c)) = (kind, acp_mcp::codex_config()) {
                launch.env.push(("CODEX_CONFIG".into(), c));
            }
            let sink_me = Chat(me.0.clone());
            let sink: acp::Sink = Arc::new(move |e| sink_me.on_event(gen, e));
            match Conn::start(launch, &cwd, sink) {
                Ok(c) => {
                    let c = Arc::new(c);
                    {
                        let mut i = me.0.lock().unwrap();
                        if i.gen != gen {
                            return; // the user picked another agent meanwhile
                        }
                        i.conn = Some(c.clone());
                        i.live.clear();
                    }
                    me.check_signin(&c, gen);
                }
                Err(e) => me.set_status("stopped", e),
            }
        });
    }

    fn check_signin(&self, c: &Conn, gen: u64) {
        let r = acp::signed_in(&c.launch);
        if self.0.lock().unwrap().gen != gen {
            return;
        }
        match r {
            Ok(true) => self.set_status("connected", "Connected".into()),
            Ok(false) => self.set_status("signin", format!("Sign in to {}.", c.launch.kind.name())),
            Err(e) => self.set_status("signin", e),
        }
    }

    fn on_event(&self, gen: u64, e: Event) {
        let session = match &e {
            Event::Text { session, .. } | Event::Tool { session, .. } | Event::Permission { session, .. } => session.clone(),
            Event::Exited { text } => {
                let name = {
                    let mut i = self.0.lock().unwrap();
                    if i.gen != gen {
                        return;
                    }
                    i.conn = None;
                    i.live.clear();
                    i.working = false;
                    i.agent.name()
                };
                if !text.trim().is_empty() {
                    let t = text.trim().to_string();
                    self.edit(|th| { th.items.push(Item::Error { text: t }); vec![th.items.len() - 1] }, true);
                }
                return self.set_status("stopped", format!("{name} stopped."));
            }
        };
        {
            let i = self.0.lock().unwrap();
            if i.gen != gen || i.thread.as_ref().and_then(|t| t.session.as_deref()) != Some(session.as_str()) {
                return;
            }
        }
        let store = matches!(e, Event::Permission { .. });
        self.edit(|t| apply(&mut t.items, &e).into_iter().collect(), store);
    }

    /// Run one turn with `texts` as the prompt, in the background.
    fn turn(&self, texts: Vec<String>) {
        self.0.lock().unwrap().working = true;
        self.push_state();
        let me = Chat(self.0.clone());
        std::thread::spawn(move || {
            let r = me.turn_blocking(texts);
            let more = {
                let mut i = me.0.lock().unwrap();
                i.working = false;
                let mut m = acp_mcp::inbox_take_unread();
                m.append(&mut i.queued);
                m
            };
            match r {
                Ok(reason) if reason == "cancelled" => me.edit(|t| { t.items.push(Item::Stopped); vec![t.items.len() - 1] }, true),
                Ok(_) => me.edit(|_| vec![], true),
                Err(e) => me.edit(|t| { t.items.push(Item::Error { text: e }); vec![t.items.len() - 1] }, true),
            }
            me.push_state();
            if !more.is_empty() {
                me.turn(vec![more.join("\n\n")]);
            }
        });
    }

    fn turn_blocking(&self, texts: Vec<String>) -> Result<String, String> {
        // wait for the connection when it is still starting
        let t0 = std::time::Instant::now();
        let conn = loop {
            let i = self.0.lock().unwrap();
            match (&i.conn, i.status.state.as_str()) {
                (Some(c), "connected") => break c.clone(),
                (_, "connecting") | (Some(_), "") if t0.elapsed().as_secs() < 90 => {}
                _ => return Err(if i.status.line.is_empty() { format!("{} is not connected.", i.agent.name()) } else { i.status.line.clone() }),
            }
            drop(i);
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let (cwd, saved, live, song, song_path) = {
            let i = self.0.lock().unwrap();
            let s = i.settings.as_ref().ok_or("No settings file.")?;
            let song = i.song.clone();
            let path = s.songs().into_iter().find(|(n, _)| *n == song).map(|(_, p)| p);
            let saved = i.thread.as_ref().and_then(|t| t.session.clone());
            let live = saved.as_ref().is_some_and(|x| i.live.contains(x));
            (s.code.clone(), saved, live, song, path)
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let kind = conn.launch.kind;
        let mcp = acp_mcp::session_servers(kind, conn.info.mcp_http);
        let meta = acp_mcp::session_meta(kind).unwrap_or(Value::Null);
        let (session, first) = rt.block_on(async {
            if let (Some(s), true) = (&saved, live) {
                return Ok::<_, String>((s.clone(), false));
            }
            if let (Some(s), true) = (&saved, conn.info.load_session) {
                if conn.load_session(s, &cwd, mcp.clone(), meta.clone()).await.is_ok() {
                    return Ok((s.clone(), false));
                }
            }
            Ok((conn.new_session(&cwd, mcp.clone(), meta.clone()).await?, true))
        })?;
        {
            let mut i = self.0.lock().unwrap();
            i.live.insert(session.clone());
            if let Some(t) = i.thread.as_mut() {
                t.session = Some(session.clone());
                save(t);
            }
        }
        let mut blocks = vec![];
        if first && !song.is_empty() {
            blocks.push(match song_path {
                Some(p) => format!("The song open in the music editor is {song} ({}).", p.display()),
                None => format!("The song open in the music editor is {song}."),
            });
        }
        blocks.extend(texts);
        rt.block_on(conn.prompt(&session, blocks)).map_err(|_| conn.stderr_tail())?
    }
}

// ------------------------------------------------------------------ commands for the UI

/// The chat for `song`: opens the song's newest thread when the song changed.
#[tauri::command]
pub fn chat_state(chat: State<Chat>, song: String) -> Value {
    let reconnect = {
        let mut i = chat.0.lock().unwrap();
        if i.song != song && !i.working {
            i.song = song.clone();
            i.thread = latest(&song);
            if let Some(t) = &i.thread {
                if t.agent != i.agent {
                    i.agent = t.agent;
                    i.conn = None;
                    i.status = Status::default();
                }
            }
        }
        i.conn.is_none() && matches!(i.status.state.as_str(), "stopped" | "") && i.status.line.is_empty()
    };
    if reconnect {
        chat.connect();
    }
    Chat::state_json(&chat.0.lock().unwrap())
}

/// Pick the agent. A thread belongs to one agent, so this starts a new thread.
#[tauri::command]
pub fn chat_use(chat: State<Chat>, agent: String) -> Result<(), String> {
    let k = Kind::parse(&agent).ok_or("No such agent")?;
    {
        let mut i = chat.0.lock().unwrap();
        if i.agent == k && (i.conn.is_some() || i.status.state == "connecting") {
            return Ok(());
        }
        if i.working {
            return Err("Stop the turn first.".into());
        }
        i.agent = k;
        i.conn = None;
        i.gen += 1;
        i.live.clear();
        i.term = None;
        i.status = Status::default();
        let song = i.song.clone();
        if i.thread.as_ref().is_some_and(|t| t.agent != k) {
            i.thread = None;
        }
        if i.thread.is_none() && !song.is_empty() {
            i.thread = Some(new_thread(&song, k));
        }
    }
    chat.connect();
    chat.push_state();
    Ok(())
}

/// Try the agent again after it stopped or failed to start.
#[tauri::command]
pub fn chat_restart(chat: State<Chat>) {
    {
        let mut i = chat.0.lock().unwrap();
        if i.conn.is_some() || i.working {
            return;
        }
        i.status = Status::default();
    }
    chat.connect();
}

#[tauri::command]
pub fn chat_new(chat: State<Chat>) -> Result<(), String> {
    {
        let mut i = chat.0.lock().unwrap();
        if i.working {
            return Err("Stop the turn first.".into());
        }
        let (song, agent) = (i.song.clone(), i.agent);
        i.thread = Some(new_thread(&song, agent));
    }
    chat.push_state();
    Ok(())
}

/// Enter in the chat box. During a turn the message goes to the agent at its next command
/// batch (the MCP server's Inbox), or as the next prompt when there is no server.
#[tauri::command]
pub fn chat_send(chat: State<Chat>, text: String) -> Result<(), String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Ok(());
    }
    let working = {
        let mut i = chat.0.lock().unwrap();
        if i.song.is_empty() {
            return Err("Open a song first.".into());
        }
        if i.thread.is_none() {
            let (song, agent) = (i.song.clone(), i.agent);
            i.thread = Some(new_thread(&song, agent));
            drop(i);
            chat.push_state();
            i = chat.0.lock().unwrap();
        }
        let w = i.working;
        if w && !acp_mcp::inbox_push(&text) {
            i.queued.push(text.clone());
        }
        w
    };
    chat.edit(|t| { t.items.push(Item::User { text: text.clone() }); vec![t.items.len() - 1] }, true);
    if !working {
        chat.turn(vec![text]);
    }
    Ok(())
}

/// Stop: `session/cancel`. The turn ends with the stop reason `cancelled`.
#[tauri::command]
pub fn chat_stop(chat: State<Chat>) {
    let i = chat.0.lock().unwrap();
    if let (true, Some(c), Some(s)) = (i.working, &i.conn, i.thread.as_ref().and_then(|t| t.session.clone())) {
        c.send(Cmd::Cancel { session: s });
    }
}

#[tauri::command]
pub fn chat_permission(chat: State<Chat>, id: u64, option: Option<String>) {
    if let Some(c) = &chat.0.lock().unwrap().conn {
        c.send(Cmd::Permission { id, option: option.clone() });
    }
    let answer = option.unwrap_or_default();
    chat.edit(
        |t| {
            let n = t.items.iter().position(|x| matches!(x, Item::Permission { id: d, .. } if *d == id));
            if let Some(n) = n {
                if let Item::Permission { answer: a, .. } = &mut t.items[n] {
                    *a = Some(answer);
                }
            }
            n.into_iter().collect()
        },
        true,
    );
}

/// **Sign in**: the agent's own login in the small terminal.
#[tauri::command]
pub fn chat_signin(chat: State<Chat>, cols: u16, rows: u16) -> Result<(), String> {
    let (conn, cwd, gen) = {
        let i = chat.0.lock().unwrap();
        let c = i.conn.clone().ok_or_else(|| format!("{} is not running.", i.agent.name()))?;
        (c, i.settings.as_ref().map(|s| s.code.clone()).unwrap_or_else(std::env::temp_dir), i.gen)
    };
    let (program, args, env) = acp::login_command(&conn.launch, &conn.info.auth_methods);
    let me = Chat(chat.0.clone());
    let t = Term::start(
        &program,
        &args,
        &env,
        &cwd,
        cols.max(20),
        rows.max(4),
        Arc::new(move |e| match e {
            TermEvent::Data(d) => emit("term", json!({ "data": d })),
            TermEvent::Exit(code) => {
                emit("term", json!({ "exit": code }));
                let c = me.0.lock().unwrap().conn.clone();
                if let Some(c) = c {
                    me.check_signin(&c, gen);
                }
                let done = me.0.lock().unwrap().status.state == "connected";
                if done {
                    me.0.lock().unwrap().term = None;
                    me.push_state();
                }
            }
        }),
    )?;
    chat.0.lock().unwrap().term = Some(t);
    chat.push_state();
    Ok(())
}

#[tauri::command]
pub fn term_write(chat: State<Chat>, data: String) -> Result<(), String> {
    match chat.0.lock().unwrap().term.as_mut() {
        Some(t) => t.write(&data),
        None => Ok(()),
    }
}

#[tauri::command]
pub fn term_resize(chat: State<Chat>, cols: u16, rows: u16) {
    if let Some(t) = &chat.0.lock().unwrap().term {
        t.resize(cols.max(20), rows.max(4));
    }
}

#[tauri::command]
pub fn term_close(chat: State<Chat>) {
    let c = {
        let mut i = chat.0.lock().unwrap();
        i.term = None;
        i.conn.clone().map(|c| (c, i.gen))
    };
    chat.push_state();
    if let Some((c, gen)) = c {
        let me = Chat(chat.0.clone());
        std::thread::spawn(move || me.check_signin(&c, gen));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_fold_into_items() {
        let mut items = vec![Item::User { text: "hi".into() }];
        let s = String::from("s");
        assert_eq!(apply(&mut items, &Event::Text { session: s.clone(), text: "He".into() }), Some(1));
        assert_eq!(apply(&mut items, &Event::Text { session: s.clone(), text: "llo".into() }), Some(1));
        let tool = Event::Tool { session: s.clone(), id: "t".into(), line: "3 commands".into(), status: "pending".into() };
        assert_eq!(apply(&mut items, &tool), Some(2));
        let done = Event::Tool { session: s.clone(), id: "t".into(), line: String::new(), status: "completed".into() };
        assert_eq!(apply(&mut items, &done), Some(2));
        // a status for a tool call never seen adds nothing
        let stray = Event::Tool { session: s.clone(), id: "x".into(), line: String::new(), status: "completed".into() };
        assert_eq!(apply(&mut items, &stray), None);
        assert_eq!(apply(&mut items, &Event::Text { session: s, text: "Done".into() }), Some(3));
        assert_eq!(
            items,
            vec![
                Item::User { text: "hi".into() },
                Item::Agent { text: "Hello".into() },
                Item::Tool { id: "t".into(), line: "3 commands".into(), status: "completed".into() },
                Item::Agent { text: "Done".into() },
            ]
        );
    }

    #[test]
    fn threads_save_and_reload_per_song() {
        let dir = std::env::temp_dir().join(format!("chat-test-{}", std::process::id()));
        let song = "test song/1";
        let mut a = new_thread(song, Kind::Claude);
        a.created = 100;
        a.items.push(Item::User { text: "one".into() });
        save_in(&dir, &a);
        let mut b = new_thread(song, Kind::Codex);
        b.created = 200;
        b.session = Some("abc".into());
        b.items.push(Item::Stopped);
        save_in(&dir, &b);
        assert_eq!(chats_folder(&dir, song), dir.join("test song_1"));
        let l = latest_in(&dir, song).unwrap();
        assert_eq!((l.id, l.agent, l.session.as_deref(), l.items), (b.id, Kind::Codex, Some("abc"), vec![Item::Stopped]));
        assert!(latest_in(&dir, "other").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
