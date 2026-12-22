//! The chat thread with the agent (docs/app_shell.md part 5): which agent, its state, the open
//! thread and its turns, threads saved per song, and the sign-in terminal. The web UI
//! (src/chat.ts) draws what this sends on the `chat` and `term` events.

use crate::acp::{self, Cmd, Conn, Event, Kind, PermOption};
use crate::acp_mcp;
use crate::acp_term::{Term, TermEvent};
use crate::agents;
use editor_core::builtin::{self, Provider};
use editor_core::credentials::Store;
use editor_core::mcp::Grant;
use editor_core::settings::{Auth, Settings};
use editor_core::spend::{self, Ledger};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, State};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Item {
    User { text: String },
    Agent { text: String },
    Tool { id: String, line: String, status: String, #[serde(default, skip_serializing_if = "String::is_empty")] detail: String },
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
    /// The built-in agent's provider (`openrouter`, `ollama`, `lmstudio`) for a thread with it;
    /// `agent` is then unused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<String>,
    /// The agent's own session id, to load the session again later.
    pub session: Option<String>,
    /// The session has had the agent's instructions with a prompt (`acp_mcp::first_prompt`).
    #[serde(default)]
    pub told: bool,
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
    switching_song: bool,
    thread: Option<Thread>,
    /// Sessions the current connection has open (made or loaded).
    live: HashSet<String>,
    /// The MCP token of each live session. A session's token is revoked when it leaves this map:
    /// the connection ends, another agent is picked, or **New chat** leaves the session behind.
    grants: HashMap<String, Grant>,
    working: bool,
    queued: Vec<String>,
    term: Option<Term>,
    /// The running cost each session reported, so each report adds only what is new.
    costs: spend::Sessions,
    /// The model option each agent's last session reported (`acp::model_option`), by agent id.
    models: HashMap<String, Value>,
    /// The effort option each agent's last session reported (`acp::effort_option`), by agent id. An
    /// agent that reported none has no entry.
    efforts: HashMap<String, Value>,
    /// The model and effort options each open session reported last, by session id: what the
    /// session is on, so a change of the picks sends only what differs.
    session_opts: HashMap<String, acp::Options>,
    /// The model an agent's own default is (a session made with no model picked), by agent id.
    defaults: HashMap<String, String>,
    /// The spending limit stopped this turn already.
    limit_hit: bool,
    /// The built-in agent's provider, when it is the picked agent (no adapter runs then).
    builtin: Option<Provider>,
    /// Stop for the built-in agent's running turn.
    cancel: Option<tokio_util::sync::CancellationToken>,
}

impl Inner {
    /// The picked agent's id: `claude`, `codex`, or a built-in provider's.
    fn agent_id(&self) -> &'static str {
        self.builtin.map(|p| p.id()).unwrap_or(self.agent.id())
    }

    fn agent_name(&self) -> &'static str {
        self.builtin.map(|p| p.name()).unwrap_or(self.agent.name())
    }

    fn new_thread(&self, song: &str) -> Thread {
        let mut t = new_thread(song, self.agent);
        t.builtin = self.builtin.map(|p| p.id().to_string());
        t
    }
}

/// The agent a thread belongs to: `claude`, `codex`, or a built-in provider's id.
pub fn thread_agent(t: &Thread) -> &str {
    t.builtin.as_deref().unwrap_or(t.agent.id())
}

impl Inner {
    /// The connection is gone or replaced: its sessions end and their tokens are revoked.
    fn end_sessions(&mut self) {
        self.conn = None;
        self.live.clear();
        self.grants.clear();
        self.session_opts.clear();
    }
}

pub struct Chat(Arc<Mutex<Inner>>);

impl Inner {
    /// Remember the model and effort lists a session reported, for the Settings pickers.
    fn keep_options(&mut self, kind: Kind, o: acp::Options) {
        if !o.model.is_null() {
            self.models.insert(kind.id().to_string(), o.model);
        }
        // what a session offers depends on its model: an agent that reports no effort now has
        // none to show
        if o.effort.is_null() {
            self.efforts.remove(kind.id());
        } else {
            self.efforts.insert(kind.id().to_string(), o.effort);
        }
    }

    /// What an open session reported: kept for the pickers, and for the next change of the picks.
    /// A session made with no model picked is on the agent's own model: that is its default.
    fn keep_session(&mut self, kind: Kind, session: &str, o: acp::Options, own_model: bool) {
        if own_model {
            if let Some(m) = o.model["current"].as_str().filter(|m| !m.is_empty()) {
                self.defaults.insert(kind.id().to_string(), m.to_string());
            }
        }
        self.session_opts.insert(session.to_string(), o.clone());
        self.keep_options(kind, o);
    }
}

/// How the chat starts an agent's adapter: what `acp::find` gives, as is. The MCP server's URL
/// and tokens never go in the environment or on the command line; each session gets its token
/// over the adapter's stdin (`acp_mcp::session_servers`).
pub fn launch_for(kind: Kind, agents: &std::path::Path) -> Result<acp::Launch, acp::Missing> {
    acp::find(kind, agents)
}

/// Take the unread messages out of the thread: the last user item with each text, from `from`
/// on. Returns whether anything was taken.
pub fn unsend(items: &mut Vec<Item>, from: usize, texts: &[String]) -> bool {
    let mut took = false;
    for text in texts {
        let at = items.iter().rposition(|x| matches!(x, Item::User { text: t } if t == text));
        if let Some(n) = at.filter(|n| *n >= from) {
            items.remove(n);
            took = true;
        }
    }
    took
}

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
        let _ = music_model::durable::write(&dir.join(format!("{}.json", t.id)), &tmp, s.as_bytes());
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
    Thread { id: format!("{t}-{n}"), song: song.into(), agent, builtin: None, session: None, told: false, created: t, items: vec![] }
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
        Event::Tool { id, line, status, detail, .. } => {
            if let Some(i) = items.iter().rposition(|x| matches!(x, Item::Tool { id: d, .. } if d == id)) {
                if let Item::Tool { line: l, status: s, detail: d, .. } = &mut items[i] {
                    if !line.is_empty() {
                        *l = line.clone();
                    }
                    if !status.is_empty() {
                        *s = status.clone();
                    }
                    if !detail.is_empty() {
                        *d = detail.clone();
                    }
                }
                Some(i)
            } else if !line.is_empty() {
                items.push(Item::Tool { id: id.clone(), line: line.clone(), status: status.clone(), detail: detail.clone() });
                Some(items.len() - 1)
            } else {
                None
            }
        }
        Event::Usage { .. } | Event::Exited { .. } => None,
    }
}

/// What the spending limit says before a turn: the chat's line when today's spend of an agent on
/// an API key has reached it, else None.
pub fn limit_before_turn(auth: Auth, spent: f64, limit: Option<f64>) -> Option<String> {
    match (auth, limit) {
        (Auth::Key, Some(l)) if spend::reached(spent, Some(l)) => Some(spend::limit_line(l)),
        _ => None,
    }
}

impl Chat {
    pub fn new(settings: Option<Settings>) -> Chat {
        let picked = settings.as_ref().and_then(|s| s.agent.use_.clone()).unwrap_or_default();
        let agent = Kind::parse(&picked).unwrap_or(Kind::Claude);
        let builtin = Provider::parse(&picked);
        Chat(Arc::new(Mutex::new(Inner {
            settings,
            agent,
            conn: None,
            gen: 0,
            status: Status { state: "stopped".into(), line: String::new() },
            song: String::new(),
            switching_song: false,
            thread: None,
            live: HashSet::new(),
            grants: HashMap::new(),
            working: false,
            queued: vec![],
            term: None,
            costs: spend::Sessions::default(),
            models: HashMap::new(),
            efforts: HashMap::new(),
            session_opts: HashMap::new(),
            defaults: HashMap::new(),
            limit_hit: false,
            builtin,
            cancel: None,
        })))
    }

    pub fn set_app(app: AppHandle) {
        let _ = APP.set(app);
    }

    fn state_json(i: &Inner) -> Value {
        json!({
            "song": i.song,
            "agent": i.agent_id(),
            "name": i.agent_name(),
            "status": i.status,
            "working": i.working,
            "term": i.term.is_some(),
            "thread": i.thread,
            "models": i.models,
            "efforts": i.efforts,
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
            if let Some(p) = i.builtin {
                i.gen += 1;
                let gen = i.gen;
                i.status = Status { state: "connecting".into(), line: String::new() };
                drop(i);
                self.push_state();
                return self.builtin_connect(p, gen);
            }
            let (agents, cwd) = (s.tools.join("agents"), s.code.clone());
            i.gen += 1;
            i.status = Status { state: "connecting".into(), line: String::new() };
            (i.agent, agents, cwd, i.gen)
        };
        self.push_state();
        let me = Chat(self.0.clone());
        std::thread::spawn(move || {
            let mut launch = match launch_for(kind, &agents) {
                Ok(l) => l,
                Err(m) => return me.set_status("missing", m.line(kind)),
            };
            // an agent set to use an API key gets it in its environment, here and only here
            match me.key_env(kind) {
                Ok(env) => launch.env.extend(env),
                Err(line) => return me.set_status("signin", line),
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
                        i.end_sessions();
                        i.conn = Some(c.clone());
                    }
                    me.check_signin(&c, gen);
                }
                Err(e) => me.set_status("stopped", e),
            }
        });
    }

    /// How `kind` signs in now, from the settings file as it is at this moment.
    fn auth(&self, kind: Kind) -> Auth {
        let i = self.0.lock().unwrap();
        i.settings.as_ref().map(|s| s.refreshed().agent.auth(kind.id())).unwrap_or_default()
    }

    /// The API key of `kind` as environment variables, when it is set to use one. The error is
    /// the line the chat shows when there is none.
    fn key_env(&self, kind: Kind) -> Result<Vec<(String, String)>, String> {
        agents::key_env(kind, self.auth(kind), &Store::app())
    }

    fn check_signin(&self, c: &Conn, gen: u64) {
        // with a key there is no sign-in: the key is in the environment the adapter started with
        if self.auth(c.launch.kind) == Auth::Key {
            if self.0.lock().unwrap().gen == gen {
                match self.key_env(c.launch.kind) {
                    Ok(_) => {
                        self.set_status("connected", "Connected".into());
                        self.fetch_options(c, gen);
                    }
                    Err(line) => self.set_status("signin", line),
                }
            }
            return;
        }
        let r = acp::signed_in(&c.launch);
        if self.0.lock().unwrap().gen != gen {
            return;
        }
        match r {
            Ok(true) => {
                self.set_status("connected", "Connected".into());
                self.fetch_options(c, gen);
            }
            Ok(false) => self.set_status("signin", format!("Sign in to {}.", c.launch.kind.name())),
            Err(e) => self.set_status("signin", e),
        }
    }

    /// Codex's models and effort levels are only known from a session. Open one when it connects,
    /// so the Settings list doesn't wait for the first chat. Nothing goes to the model.
    fn fetch_options(&self, c: &Conn, gen: u64) {
        let kind = c.launch.kind;
        if !matches!(kind, Kind::Codex) || self.0.lock().unwrap().models.contains_key(kind.id()) {
            return;
        }
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        let Ok((_, o)) = rt.block_on(c.new_session(&std::env::temp_dir(), vec![], Value::Null, None, None)) else { return };
        {
            let mut i = self.0.lock().unwrap();
            if i.gen != gen {
                return;
            }
            if let Some(m) = o.model["current"].as_str().filter(|m| !m.is_empty()) {
                i.defaults.insert(kind.id().to_string(), m.to_string());
            }
            i.keep_options(kind, o);
        }
        self.push_state();
    }

    /// The spending limit as it is in the settings file now.
    fn limit(&self) -> Option<f64> {
        let i = self.0.lock().unwrap();
        i.settings.as_ref().and_then(|s| s.refreshed().agent.daily_limit)
    }

    /// A session's running cost: what is new goes into today's spend of an agent on an API key,
    /// and the limit stops the agent once today's spend reaches it.
    fn on_usage(&self, kind: Kind, session: &str, total: f64, currency: &str) {
        let added = self.0.lock().unwrap().costs.report(session, total, currency);
        // on a subscription the plan pays: nothing is counted
        if added <= 0.0 || self.auth(kind) != Auth::Key {
            return;
        }
        let spent = match Ledger::app().add(kind.id(), &spend::today(), added) {
            Ok(s) => s,
            Err(e) => return eprintln!("spend: {e}"),
        };
        if let Some(line) = limit_before_turn(Auth::Key, spent, self.limit()) {
            self.limit_stop(line);
        }
    }

    /// Today's limit is reached: no new batch starts, the batch that is running finishes, then the
    /// turn ends with the limit's line in the chat. The song stays as the last whole batch left it.
    fn limit_stop(&self, line: String) {
        let halt = acp_mcp::halt();
        if let Some(h) = &halt {
            h.set(Some(line.clone()));
        }
        {
            let mut i = self.0.lock().unwrap();
            if !i.working || i.limit_hit {
                return;
            }
            i.limit_hit = true;
        }
        self.edit(|t| { t.items.push(Item::Error { text: line }); vec![t.items.len() - 1] }, true);
        let me = Chat(self.0.clone());
        std::thread::spawn(move || {
            if let Some(h) = &halt {
                h.wait_idle(std::time::Duration::from_secs(600));
            }
            let i = me.0.lock().unwrap();
            if let (true, Some(c), Some(s)) = (i.working, &i.conn, i.thread.as_ref().and_then(|t| t.session.clone())) {
                c.send(Cmd::Cancel { session: s });
            }
        });
    }

    fn on_event(&self, gen: u64, e: Event) {
        if let Event::Usage { session, total, currency } = &e {
            let kind = {
                let i = self.0.lock().unwrap();
                if i.gen != gen || !i.live.contains(session) {
                    return;
                }
                i.conn.as_ref().map(|c| c.launch.kind).unwrap_or(i.agent)
            };
            return self.on_usage(kind, session, *total, currency);
        }
        let session = match &e {
            Event::Usage { .. } => return,
            Event::Text { session, .. } | Event::Tool { session, .. } => session.clone(),
            Event::Exited { text } => {
                let name = {
                    let mut i = self.0.lock().unwrap();
                    if i.gen != gen {
                        return;
                    }
                    i.end_sessions();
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
        self.edit(|t| apply(&mut t.items, &e).into_iter().collect(), false);
    }

    /// Run one turn with `texts` as the prompt, in the background. Messages the agent didn't read
    /// go out as the next turn when the turn ends; after **Stop** they go back in the chat box.
    fn turn(&self, texts: Vec<String>) {
        let from = {
            let mut i = self.0.lock().unwrap();
            i.working = true;
            i.limit_hit = false;
            i.thread.as_ref().map(|t| t.items.len()).unwrap_or(0)
        };
        self.push_state();
        let me = Chat(self.0.clone());
        std::thread::spawn(move || {
            // the agent's transport tools work while this guard is held
            let r = {
                let _turn = acp_mcp::turn().map(|t| t.enter());
                me.turn_blocking(texts)
            };
            let stopped = matches!(&r, Ok(reason) if reason == "cancelled");
            let more = {
                let mut i = me.0.lock().unwrap();
                let mut m = acp_mcp::inbox_take_unread();
                m.append(&mut i.queued);
                if i.switching_song { m.clear(); }
                m
            };
            match r {
                Ok(_) if stopped => me.stopped(more.clone(), from),
                Ok(_) => me.edit(|_| vec![], true),
                Err(e) => me.edit(|t| { t.items.push(Item::Error { text: e }); vec![t.items.len() - 1] }, true),
            }
            let continue_turn = {
                let mut i = me.0.lock().unwrap();
                i.working = false;
                !i.switching_song && !stopped && !more.is_empty()
            };
            me.push_state();
            if continue_turn {
                me.turn(vec![more.join("\n\n")]);
            }
        });
    }

    /// The turn was stopped. Messages typed during it that the agent never read leave the thread
    /// and go back in the chat box (the UI puts them before what is typed there); nothing is sent.
    fn stopped(&self, unread: Vec<String>, from: usize) {
        let i = &mut *self.0.lock().unwrap();
        let Some(t) = i.thread.as_mut() else { return };
        let took = unsend(&mut t.items, from, &unread);
        t.items.push(Item::Stopped);
        save(t);
        if took {
            emit("chat", json!({ "kind": "thread", "thread": t }));
        } else {
            emit("chat", json!({ "kind": "item", "thread": t.id, "i": t.items.len() - 1, "item": Item::Stopped }));
        }
        if !unread.is_empty() {
            emit("chat", json!({ "kind": "unread", "thread": t.id, "texts": unread }));
        }
    }

    fn turn_blocking(&self, texts: Vec<String>) -> Result<String, String> {
        if let Some(p) = self.0.lock().unwrap().builtin {
            return self.builtin_turn(p, texts);
        }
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
        let kind = conn.launch.kind;
        let (cwd, saved, live, song, song_path, model, effort, limit, own, open_opts) = {
            let i = self.0.lock().unwrap();
            let s = i.settings.as_ref().ok_or("No settings file.")?;
            let song = i.song.clone();
            let path = s.songs().into_iter().find(|(n, _)| *n == song).map(|(_, p)| p);
            let saved = i.thread.as_ref().and_then(|t| t.session.clone());
            let live = saved.as_ref().is_some_and(|x| i.live.contains(x));
            let now = s.refreshed();
            let own = i.defaults.get(kind.id()).cloned();
            let open_opts = saved.as_ref().and_then(|x| i.session_opts.get(x).cloned());
            (s.code.clone(), saved, live, song, path, now.agent.model(kind.id()), now.agent.effort(kind.id()), now.agent.daily_limit, own, open_opts)
        };
        // what the user asks of a song that is still empty is what done holds it against
        if let (Some(p), Some(s)) = (&song_path, self.0.lock().unwrap().settings.clone()) {
            editor_core::project::keep_first_message(&s, p, &texts.join("\n\n"));
        }
        // the spending limit: no turn starts once today's spend has reached it, and a raised
        // limit or a new day lets batches run again
        let auth = self.auth(kind);
        let blocked = limit_before_turn(auth, Ledger::app().spent(kind.id(), &spend::today()), limit);
        if let Some(h) = acp_mcp::halt() {
            h.set(blocked.clone());
        }
        if let Some(line) = blocked {
            return Err(line);
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let meta = acp_mcp::session_meta(kind).unwrap_or(Value::Null);
        // each session made or loaded here gets a token of its own; a failed attempt's token is
        // revoked when it drops
        // a session made or loaded here starts on the model and effort picked in the settings
        let (session, first, grant, option) = rt.block_on(async {
            if let (Some(s), true) = (&saved, live) {
                // the picks may have changed since the session started (Settings, or the chat's own
                // menus during an earlier turn): the session goes on, on the new model and effort
                let o = match open_opts {
                    Some(o) => conn.change_options(s, o.model, o.effort, model.clone().or(own), effort.clone()).await.ok(),
                    None => None,
                };
                return Ok::<_, String>((s.clone(), false, None, o));
            }
            if let (Some(s), true) = (&saved, conn.info.load_session) {
                let g = acp_mcp::grant(kind);
                let mcp = acp_mcp::session_servers(conn.info.mcp_http, g.as_ref());
                if let Ok(o) = conn.load_session(s, &cwd, mcp, meta.clone(), model.clone(), effort.clone()).await {
                    return Ok((s.clone(), false, g, Some(o)));
                }
            }
            let g = acp_mcp::grant(kind);
            let mcp = acp_mcp::session_servers(conn.info.mcp_http, g.as_ref());
            let (s, o) = conn.new_session(&cwd, mcp, meta.clone(), model.clone(), effort.clone()).await?;
            Ok((s, true, g, Some(o)))
        })?;
        // the agent's instructions go with the first prompt of a session, the same text for
        // every agent (acp_mcp::first_prompt)
        let had = self.0.lock().unwrap().thread.as_ref().is_some_and(|t| t.told);
        let instructions = if song != SETUP { acp_mcp::first_prompt(first, had, grant.as_ref()) } else { None };
        {
            let mut i = self.0.lock().unwrap();
            let changed = option.is_some() && !first && live;
            if let Some(o) = option {
                i.keep_session(kind, &session, o, first && model.is_none());
            }
            // a connection that was replaced meanwhile keeps no token
            if i.conn.as_ref().is_some_and(|c| Arc::ptr_eq(c, &conn)) {
                i.live.insert(session.clone());
                if let Some(g) = grant {
                    i.grants.insert(session.clone(), g);
                }
            }
            if let Some(t) = i.thread.as_mut() {
                t.session = Some(session.clone());
                save(t);
            }
            drop(i);
            if changed {
                self.push_state();
            }
        }
        let mut blocks = vec![];
        let sent = instructions.is_some();
        blocks.extend(instructions);
        if first && !song.is_empty() && song != SETUP {
            blocks.push(match song_path {
                Some(p) => format!("The song open in the music editor is {song} ({}).", p.display()),
                None => format!("The song open in the music editor is {song}."),
            });
        }
        blocks.extend(texts);
        let end = rt.block_on(conn.prompt(&session, blocks)).map_err(|_| conn.stderr_tail())?;
        // the prompt reached the agent: this session is not sent the instructions again
        if sent {
            let mut i = self.0.lock().unwrap();
            if let Some(t) = i.thread.as_mut().filter(|t| t.session.as_deref() == Some(session.as_str())) {
                t.told = true;
                save(t);
            }
        }
        end
    }
}

// ------------------------------------------------------------------ the built-in agent

/// The built-in agent's settings for one turn or check: the model, and OpenRouter's key from
/// Credential Manager. The key goes only into the request's header.
fn builtin_config(p: Provider, s: &Settings) -> Result<builtin::Config, String> {
    let key = if p.needs_key() { Store::app().get(p.id())?.filter(|k| !k.trim().is_empty()) } else { None };
    Ok(builtin::Config::new(p, s.agent.model(p.id()).as_deref().unwrap_or(""), key))
}

/// The earlier turns of a thread as chat messages: user and agent text, without the messages of
/// the turn that starts now (the last user items with `texts`).
pub fn builtin_history(items: &[Item], texts: &[String]) -> Vec<Value> {
    let mut items: Vec<&Item> = items.iter().collect();
    while let Some(Item::User { text }) = items.last() {
        if !texts.iter().any(|t| t == text) {
            break;
        }
        items.pop();
    }
    let pairs: Vec<(bool, String)> = items
        .into_iter()
        .filter_map(|it| match it {
            Item::User { text } => Some((true, text.clone())),
            Item::Agent { text } => Some((false, text.clone())),
            _ => None,
        })
        .collect();
    builtin::history(&pairs)
}

/// The built-in agent's turn, drawn in the chat like an adapter's.
struct BuiltinHooks {
    chat: Chat,
    provider: Provider,
}

impl builtin::Hooks for BuiltinHooks {
    fn event(&self, e: builtin::Event) {
        let e = match e {
            builtin::Event::Text(text) => Event::Text { session: String::new(), text },
            builtin::Event::Tool { id, line, status, detail } => Event::Tool { session: String::new(), id, line, status, detail },
        };
        self.chat.edit(|t| apply(&mut t.items, &e).into_iter().collect(), false);
    }

    /// OpenRouter's cost goes into today's spend of `openrouter`; local models cost nothing.
    fn cost(&self, usd: f64) -> Option<String> {
        if !self.provider.needs_key() {
            return None;
        }
        let spent = match Ledger::app().add(self.provider.id(), &spend::today(), usd) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("spend: {e}");
                return None;
            }
        };
        limit_before_turn(Auth::Key, spent, self.chat.limit())
    }
}

impl Chat {
    /// Check the provider in the background: running, the key taken, a model there.
    fn builtin_connect(&self, p: Provider, gen: u64) {
        let me = Chat(self.0.clone());
        std::thread::spawn(move || {
            let s = me.0.lock().unwrap().settings.as_ref().map(|s| s.refreshed());
            let Some(s) = s else { return me.set_status("missing", "No settings file.".into()) };
            let r = match builtin_config(p, &s) {
                Ok(cfg) => tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())
                    .map(|rt| rt.block_on(builtin::check(&cfg))),
                Err(e) => Err(e),
            };
            if me.0.lock().unwrap().gen != gen {
                return;
            }
            match r {
                Ok(c) if c.ok => me.set_status("connected", "Connected".into()),
                Ok(c) => me.set_status("stopped", c.line),
                Err(e) => me.set_status("stopped", e),
            }
        });
    }

    fn builtin_turn(&self, p: Provider, texts: Vec<String>) -> Result<String, String> {
        let (cfg, limit, song, song_path, history) = {
            let i = self.0.lock().unwrap();
            let s = i.settings.as_ref().ok_or("No settings file.")?.refreshed();
            let song = i.song.clone();
            let path = s.songs().into_iter().find(|(n, _)| *n == song).map(|(_, p)| p);
            let history = i.thread.as_ref().map(|t| builtin_history(&t.items, &texts)).unwrap_or_default();
            (builtin_config(p, &s)?, s.agent.daily_limit, song, path, history)
        };
        let direct = acp_mcp::direct(p.id()).ok_or("The editor's tools are not running.")?;
        // the spending limit, as for an agent on a key: OpenRouter only, local models cost nothing
        let auth = if p.needs_key() { Auth::Key } else { Auth::Subscription };
        let blocked = limit_before_turn(auth, Ledger::app().spent(p.id(), &spend::today()), limit);
        direct.halt().set(blocked.clone());
        if let Some(line) = blocked {
            return Err(line);
        }
        let mut blocks = vec![];
        if history.is_empty() && !song.is_empty() && song != SETUP {
            blocks.push(match song_path {
                Some(p) => format!("The song open in the music editor is {song} ({}).", p.display()),
                None => format!("The song open in the music editor is {song}."),
            });
        }
        blocks.extend(texts);
        let cancel = tokio_util::sync::CancellationToken::new();
        self.0.lock().unwrap().cancel = Some(cancel.clone());
        let hooks = BuiltinHooks { chat: Chat(self.0.clone()), provider: p };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let r = rt.block_on(builtin::turn(&cfg, history, &blocks.join("\n\n"), &direct, &hooks, &cancel));
        self.0.lock().unwrap().cancel = None;
        match r {
            Ok(builtin::End::Done) => Ok("end_turn".into()),
            Ok(builtin::End::Stopped) => Ok("cancelled".into()),
            Err(e) => Err(e),
        }
    }
}

// ------------------------------------------------------------------ commands for the UI

/// The chat for `song`: opens the song's newest thread when the song changed.
#[tauri::command]
pub fn chat_state(chat: State<Chat>, song: String) -> Value {
    let reconnect = {
        let mut i = chat.0.lock().unwrap();
        if i.song != song && i.working && !i.switching_song {
            i.switching_song = true;
            if let Some(c) = &i.cancel {
                c.cancel();
            } else if let (Some(conn), Some(session)) = (&i.conn, i.thread.as_ref().and_then(|t| t.session.clone())) {
                conn.send(Cmd::Cancel { session });
            }
        }
        if !i.working {
            i.switching_song = false;
        }
        if i.song != song && !i.working {
            i.song = song.clone();
            i.thread = latest(&song);
            let picked = i.thread.as_ref().map(|t| (thread_agent(t).to_string(), t.agent, t.builtin.as_deref().and_then(Provider::parse)));
            if let Some((id, agent, builtin)) = picked {
                if id != i.agent_id() {
                    i.agent = agent;
                    i.builtin = builtin;
                    i.end_sessions();
                    i.status = Status::default();
                }
            }
        }
        i.conn.is_none() && matches!(i.status.state.as_str(), "stopped" | "") && i.status.line.is_empty()
    };
    if reconnect {
        chat.connect();
    }
    {
        // the effort levels depend on the model: show the open session's own
        let mut i = chat.0.lock().unwrap();
        let kind = i.agent;
        let opts = i.thread.as_ref().and_then(|t| t.session.as_ref()).and_then(|s| i.session_opts.get(s)).cloned();
        if let (Some(o), None) = (opts, i.builtin) {
            i.keep_options(kind, o);
        }
    }
    Chat::state_json(&chat.0.lock().unwrap())
}

/// The thread of the setup screens (Settings > Agent, the first-run wizard) is not a song's. It
/// has this name, and the first prompt does not name an open song.
pub const SETUP: &str = "Setup";

/// Pick the agent. A thread belongs to one agent, so this starts a new thread.
#[tauri::command]
pub fn chat_use(chat: State<Chat>, agent: String) -> Result<(), String> {
    use_agent(&chat, &agent)
}

fn use_agent(chat: &Chat, agent: &str) -> Result<(), String> {
    let builtin = Provider::parse(agent);
    let k = match builtin {
        Some(_) => chat.0.lock().unwrap().agent,
        None => Kind::parse(agent).ok_or("No such agent")?,
    };
    {
        let mut i = chat.0.lock().unwrap();
        let same = i.agent_id() == agent;
        if same && (i.conn.is_some() || i.status.state == "connecting" || (builtin.is_some() && i.status.state == "connected")) {
            return Ok(());
        }
        if i.working {
            return Err("Stop the turn first.".into());
        }
        i.agent = k;
        i.builtin = builtin;
        i.end_sessions();
        i.gen += 1;
        i.term = None;
        i.status = Status::default();
        let song = i.song.clone();
        if i.thread.as_ref().is_some_and(|t| thread_agent(t) != agent) {
            i.thread = None;
        }
        if i.thread.is_none() && !song.is_empty() {
            i.thread = Some(i.new_thread(&song));
        }
    }
    chat.connect();
    chat.push_state();
    Ok(())
}

/// The chat's model and effort menus changed the settings: put the open session on them now, so
/// the next message uses them and the effort menu shows the levels of the new model. The session
/// and its conversation stay. Does nothing while a turn runs (the next turn applies them), or
/// when there is no open session (a new one starts on the settings).
#[tauri::command]
pub async fn chat_apply(chat: State<'_, Chat>) -> Result<(), String> {
    let me = Chat(chat.0.clone());
    tauri::async_runtime::spawn_blocking(move || me.apply_picks()).await.map_err(|e| e.to_string())?
}

impl Chat {
    fn apply_picks(&self) -> Result<(), String> {
        let (conn, session, kind, model, effort, opts) = {
            let i = self.0.lock().unwrap();
            let (Some(conn), Some(session)) = (i.conn.clone(), i.thread.as_ref().and_then(|t| t.session.clone())) else { return Ok(()) };
            if i.working || i.builtin.is_some() || !i.live.contains(&session) {
                return Ok(());
            }
            let Some(opts) = i.session_opts.get(&session).cloned() else { return Ok(()) };
            let kind = conn.launch.kind;
            let s = i.settings.as_ref().ok_or("No settings file.")?.refreshed();
            let model = s.agent.model(kind.id()).or_else(|| i.defaults.get(kind.id()).cloned());
            (conn, session, kind, model, s.agent.effort(kind.id()), opts)
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let r = rt.block_on(conn.change_options(&session, opts.model, opts.effort, model, effort));
        {
            let mut i = self.0.lock().unwrap();
            if let Ok(o) = &r {
                i.keep_session(kind, &session, o.clone(), false);
            }
        }
        self.push_state();
        r.map(|_| ())
    }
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
        let song = i.song.clone();
        // the newest thread is the one a song opens with, so the old session is never used
        // again: it ends here and its token is revoked
        if let Some(s) = i.thread.as_ref().and_then(|t| t.session.clone()) {
            i.grants.remove(&s);
            i.live.remove(&s);
        }
        i.thread = Some(i.new_thread(&song));
    }
    chat.push_state();
    Ok(())
}

/// Enter in the chat box. During a turn the message goes to the agent at its next command
/// batch (the MCP server's Inbox), or as the next prompt when there is no server.
#[tauri::command]
pub fn chat_send(chat: State<Chat>, text: String, song: String) -> Result<(), String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Ok(());
    }
    let working = {
        let mut i = chat.0.lock().unwrap();
        if i.song.is_empty() || i.song != song {
            return Err("Wait for this project’s chat to open.".into());
        }
        if i.thread.is_none() {
            let song = i.song.clone();
            i.thread = Some(i.new_thread(&song));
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
    // the built-in agent: the request ends, and a running batch stops at its next line
    if let (true, Some(c)) = (i.working, &i.cancel) {
        c.cancel();
        return;
    }
    if let (true, Some(c), Some(s)) = (i.working, &i.conn, i.thread.as_ref().and_then(|t| t.session.clone())) {
        c.send(Cmd::Cancel { session: s });
    }
}

/// **Sign in**: the agent's own login in the small terminal.
#[tauri::command]
pub fn chat_signin(chat: State<Chat>, cols: u16, rows: u16) -> Result<(), String> {
    start_signin(&chat, cols, rows)
}

/// **Sign in** from the setup screens: picks `agent`, starts it when it isn't running, waits for
/// it, then opens the same terminal. The wait is why this is not a plain command.
#[tauri::command]
pub async fn agent_signin(chat: State<'_, Chat>, agent: String, cols: u16, rows: u16) -> Result<(), String> {
    let me = Chat(chat.0.clone());
    tauri::async_runtime::spawn_blocking(move || {
        use_agent(&me, &agent)?;
        let t0 = std::time::Instant::now();
        loop {
            let (state, line, has_conn) = {
                let i = me.0.lock().unwrap();
                (i.status.state.clone(), i.status.line.clone(), i.conn.is_some())
            };
            match state.as_str() {
                // "signin" and "connected" both have a connection to run the login on
                "signin" | "connected" if has_conn => break,
                "missing" | "stopped" => return Err(if line.is_empty() { "The agent didn't start.".to_string() } else { line }),
                _ if t0.elapsed().as_secs() > 60 => return Err("The agent didn't start in time.".into()),
                _ => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
        start_signin(&me, cols, rows)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Start the agent again, so a changed way of signing in or a new key takes effect. Ends its
/// sessions and their tokens.
#[tauri::command]
pub fn agent_reconnect(chat: State<Chat>) -> Result<(), String> {
    {
        let mut i = chat.0.lock().unwrap();
        if i.working {
            return Err("Stop the turn first.".into());
        }
        i.end_sessions();
        i.gen += 1;
        i.term = None;
        i.status = Status::default();
    }
    chat.connect();
    chat.push_state();
    Ok(())
}

/// A message to the agent from a setup screen, with no song open ("Have the agent set it up").
/// The agent's answers and permission questions arrive on the `chat` event like any thread's.
#[tauri::command]
pub fn agent_prompt(chat: State<Chat>, text: String) -> Result<(), String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Ok(());
    }
    let need_connect = {
        let mut i = chat.0.lock().unwrap();
        if i.working {
            return Err("The agent is working.".into());
        }
        i.song = SETUP.into();
        i.thread = Some(i.new_thread(SETUP));
        i.conn.is_none() && i.builtin.is_none() && i.status.state != "connecting"
    };
    if need_connect {
        chat.connect();
    }
    chat.push_state();
    chat.edit(|t| { t.items.push(Item::User { text: text.clone() }); vec![t.items.len() - 1] }, true);
    chat.turn(vec![text]);
    Ok(())
}

fn start_signin(chat: &Chat, cols: u16, rows: u16) -> Result<(), String> {
    let (conn, cwd, gen) = {
        let i = chat.0.lock().unwrap();
        let c = i.conn.clone().ok_or_else(|| format!("{} is not running.", i.agent.name()))?;
        (c, i.settings.as_ref().map(|s| s.code.clone()).unwrap_or_else(std::env::temp_dir), i.gen)
    };
    if chat.auth(conn.launch.kind) == Auth::Key {
        return Err(format!("{} uses an API key.", conn.launch.kind.name()));
    }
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
        let tool = Event::Tool { session: s.clone(), id: "t".into(), line: "3 commands".into(), status: "pending".into(), detail: String::new() };
        assert_eq!(apply(&mut items, &tool), Some(2));
        let done = Event::Tool { session: s.clone(), id: "t".into(), line: String::new(), status: "completed".into(), detail: String::new() };
        assert_eq!(apply(&mut items, &done), Some(2));
        // a status for a tool call never seen adds nothing
        let stray = Event::Tool { session: s.clone(), id: "x".into(), line: String::new(), status: "completed".into(), detail: String::new() };
        assert_eq!(apply(&mut items, &stray), None);
        assert_eq!(apply(&mut items, &Event::Text { session: s, text: "Done".into() }), Some(3));
        assert_eq!(
            items,
            vec![
                Item::User { text: "hi".into() },
                Item::Agent { text: "Hello".into() },
                Item::Tool { id: "t".into(), line: "3 commands".into(), status: "completed".into(), detail: String::new() },
                Item::Agent { text: "Done".into() },
            ]
        );
    }

    #[test]
    fn a_failed_call_keeps_what_failed() {
        let mut items = vec![];
        let s = String::from("s");
        let tool = Event::Tool { session: s.clone(), id: "t".into(), line: "9 commands".into(), status: "pending".into(), detail: String::new() };
        apply(&mut items, &tool);
        let failed = Event::Tool { session: s, id: "t".into(), line: String::new(), status: "failed".into(), detail: "mix drums pan=-10\npan: -10 is outside -1 .. 1".into() };
        assert_eq!(apply(&mut items, &failed), Some(0));
        assert_eq!(items, vec![Item::Tool { id: "t".into(), line: "9 commands".into(), status: "failed".into(), detail: "mix drums pan=-10\npan: -10 is outside -1 .. 1".into() }]);
        // saved threads from before have no detail
        let old: Item = serde_json::from_str(r#"{"role":"tool","id":"t","line":"2 commands","status":"completed"}"#).unwrap();
        assert_eq!(old, Item::Tool { id: "t".into(), line: "2 commands".into(), status: "completed".into(), detail: String::new() });
    }

    #[test]
    fn stop_takes_unread_messages_out_of_the_thread() {
        let u = |t: &str| Item::User { text: t.into() };
        let a = |t: &str| Item::Agent { text: t.into() };
        // "same" was sent in an earlier turn too; only the copy from this turn (from 2) goes
        let mut items = vec![u("same"), a("ok"), u("build the drop"), a("Working"), u("same"), u("hats quieter"), a("more")];
        assert!(unsend(&mut items, 2, &["same".into(), "hats quieter".into()]));
        assert_eq!(items, vec![u("same"), a("ok"), u("build the drop"), a("Working"), a("more")]);
        // a text not in this turn takes nothing
        assert!(!unsend(&mut items, 2, &["same".into()]));
        assert!(!unsend(&mut items, 0, &[]));
    }

    /// The adapter's process gets nothing of the MCP server: no token, no URL, no port, no
    /// CODEX_CONFIG. Checks the launch spec the chat really uses, with a live server and live
    /// session tokens, and this process's own environment the adapter inherits.
    #[test]
    fn no_token_in_the_adapters_environment_or_command_line() {
        if !crate::acp::tests::installed(&[Kind::Claude, Kind::Codex]) {
            return;
        }
        let srv = crate::acp_mcp::tests::server();
        let agents = editor_core::settings::Settings::load().unwrap().tools.join("agents");
        for k in [Kind::Claude, Kind::Codex] {
            let g = acp_mcp::grant(k).unwrap();
            let l = launch_for(k, &agents).unwrap_or_else(|m| panic!("{}", m.line(k)));
            let port = srv.port().to_string();
            let mut words: Vec<String> = l.args.clone();
            words.push(l.program.display().to_string());
            for (key, v) in &l.env {
                words.push(key.clone());
                words.push(v.clone());
            }
            for w in &words {
                assert!(!w.contains(g.token()), "{k:?}: the token in {w}");
                assert!(!w.contains(&srv.url()) && !w.contains(&port), "{k:?}: the server in {w}");
                assert!(!w.to_lowercase().contains("bearer") && !w.contains("mcp_servers"), "{k:?}: {w}");
            }
            assert!(l.env.iter().all(|(key, _)| key != "CODEX_CONFIG"), "{k:?}");
            let keys: Vec<&str> = l.env.iter().map(|(key, _)| key.as_str()).collect();
            let want: &[&str] = if k == Kind::Claude { &["CLAUDE_CODE_EXECUTABLE"] } else { &["CODEX_PATH", "CODEX_HOME", "INITIAL_AGENT_MODE"] };
            assert_eq!(keys, want);
            for (key, v) in std::env::vars() {
                assert!(!v.contains(g.token()) && !key.contains(g.token()), "the token in this process's {key}");
            }
        }
    }

    #[test]
    fn the_limit_stops_only_an_agent_on_a_key_at_or_over_it() {
        assert_eq!(limit_before_turn(Auth::Key, 5.0, Some(5.0)).as_deref(), Some("Today's limit of $5.00 is reached."));
        assert_eq!(limit_before_turn(Auth::Key, 4.99, Some(5.0)), None);
        assert_eq!(limit_before_turn(Auth::Key, 100.0, None), None);
        // the plan pays on a subscription
        assert_eq!(limit_before_turn(Auth::Subscription, 100.0, Some(5.0)), None);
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

    #[test]
    fn a_builtin_thread_keeps_its_provider_and_old_threads_still_load() {
        let mut t = new_thread("s", Kind::Claude);
        assert_eq!(thread_agent(&t), "claude");
        t.builtin = Some("ollama".into());
        assert_eq!(thread_agent(&t), "ollama");
        let back: Thread = serde_json::from_value(serde_json::to_value(&t).unwrap()).unwrap();
        assert_eq!(back.builtin.as_deref(), Some("ollama"));
        // a thread saved before the built-in agent has no such field
        let old = json!({ "id": "1", "song": "s", "agent": "codex", "session": null, "created": 1, "items": [] });
        let old: Thread = serde_json::from_value(old).unwrap();
        assert_eq!(thread_agent(&old), "codex");
        assert_eq!(old.builtin, None);
    }

    #[test]
    fn builtin_history_is_the_earlier_text_without_this_turn() {
        let items = vec![
            Item::User { text: "make a beat".into() },
            Item::Tool { id: "1".into(), line: "3 commands".into(), status: "completed".into(), detail: String::new() },
            Item::Agent { text: "Done.".into() },
            Item::Error { text: "Ollama is not running.".into() },
            Item::User { text: "louder".into() },
        ];
        let h = builtin_history(&items, &["louder".to_string()]);
        assert_eq!(h, vec![json!({"role": "user", "content": "make a beat"}), json!({"role": "assistant", "content": "Done."})]);
    }
}
