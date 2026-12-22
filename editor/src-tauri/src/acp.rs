//! The agent connection: finds an ACP adapter, starts it as a hidden process, and speaks ACP
//! (Agent Client Protocol) to it through the official `agent-client-protocol` crate.
//!
//! One `Conn` is one running adapter. The chat (`acp_chat.rs`) sends it commands (new session,
//! prompt, cancel) and gets back `Event`s it draws as the thread.

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    CancelNotification, ContentBlock, InitializeRequest, LoadSessionRequest, NewSessionRequest, PromptRequest,
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse, SelectedPermissionOutcome,
    SessionNotification, SetSessionConfigOptionRequest, SetSessionModeRequest, TextContent,
};
use agent_client_protocol::{ByteStreams, Client};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

// ------------------------------------------------------------------ which agent, and where

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Claude,
    Codex,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Claude => "Claude",
            Kind::Codex => "Codex",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Kind::Claude => "claude",
            Kind::Codex => "codex",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "claude" => Some(Kind::Claude),
            "codex" => Some(Kind::Codex),
            _ => None,
        }
    }
    /// The npm package of the adapter, and the folder under `<tools>\agents` it is installed in.
    pub fn package(self) -> &'static str {
        match self {
            Kind::Claude => "@agentclientprotocol/claude-agent-acp",
            Kind::Codex => "@agentclientprotocol/codex-acp",
        }
    }
    fn env_override(self) -> &'static str {
        match self {
            Kind::Claude => "MUSIC_EDITOR_CLAUDE_ACP",
            Kind::Codex => "MUSIC_EDITOR_CODEX_ACP",
        }
    }
}

/// How to start one adapter: the program, its arguments and the extra environment, plus the
/// vendor's own CLI (the user's installed `claude` or `codex`) the adapter drives.
#[derive(Clone, Debug)]
pub struct Launch {
    pub kind: Kind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cli: PathBuf,
}

/// What is missing when an agent can't start. The text is the short line the chat shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Missing {
    Cli,
    Node,
    Adapter,
    Lock,
}

impl Missing {
    pub fn line(&self, k: Kind) -> String {
        match self {
            Missing::Cli => format!("{} is not installed.", k.name()),
            Missing::Node => "Node.js is not installed.".into(),
            Missing::Adapter => format!("The {} adapter is not installed.", k.name()),
            Missing::Lock => format!("{} could not start.", k.name()),
        }
    }
}

/// Find `name` (plus Windows extensions) in PATH.
pub fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        vec![".exe".into(), ".cmd".into(), ".bat".into(), String::new()]
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        for e in &exts {
            let p = dir.join(format!("{name}{e}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// The user's own installed vendor CLI. An npm `.cmd` shim is followed to the real program, since
/// the adapters start the CLI directly. Never the copy bundled with an adapter.
pub fn find_cli(kind: Kind) -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    match kind {
        Kind::Claude => {
            if let Some(p) = on_path("claude") {
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd")) {
                    let real = p.with_file_name("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
                    if real.is_file() {
                        return Some(real);
                    }
                } else {
                    return Some(p);
                }
            }
            // the native installer puts it here, sometimes without adding PATH for this process
            home.map(|h| h.join(".local/bin/claude.exe")).filter(|p| p.is_file())
        }
        Kind::Codex => on_path("codex")
            .or_else(|| local.map(|l| l.join("Programs/OpenAI/Codex/bin/codex.exe")).filter(|p| p.is_file())),
    }
}

/// The adapter's entry script installed with npm under `<agents>\<kind>\node_modules`.
fn adapter_script(kind: Kind, agents: &Path) -> PathBuf {
    agents.join(kind.id()).join("node_modules").join(kind.package()).join("dist/index.js")
}

/// Where an adapter is and how to start it. Order: the `MUSIC_EDITOR_<KIND>_ACP` override (a
/// script or a program), then the app's agents folder (`<tools>\agents\<kind>`), then the
/// adapter's own command on PATH (a global npm install).
pub fn find(kind: Kind, agents: &Path) -> Result<Launch, Missing> {
    let cli = find_cli(kind).ok_or(Missing::Cli)?;
    let node = on_path("node");
    let script = std::env::var(kind.env_override())
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(adapter_script(kind, agents)).filter(|p| p.is_file()));
    let (program, args) = match script {
        Some(s) if s.extension().is_some_and(|e| e == "js") => (node.ok_or(Missing::Node)?, vec![s.display().to_string()]),
        Some(s) => (s, vec![]),
        None => {
            let bin = match kind {
                Kind::Claude => "claude-agent-acp",
                Kind::Codex => "codex-acp",
            };
            match on_path(bin) {
                Some(p) => (p, vec![]),
                None => return Err(Missing::Adapter),
            }
        }
    };
    let env = match kind {
        // claude-agent-acp: CLAUDE_CODE_EXECUTABLE picks the CLI it runs (dist/claude-cli.js)
        Kind::Claude => vec![("CLAUDE_CODE_EXECUTABLE".into(), cli.display().to_string())],
        // codex-acp: CODEX_PATH picks the CLI it runs as `codex app-server`
        // CODEX_HOME is the editor's own Codex folder; the mode is full access and never asks
        Kind::Codex => {
            let home = crate::agent_lock::codex_home(agents).map_err(|_| Missing::Lock)?;
            vec![
                ("CODEX_PATH".into(), cli.display().to_string()),
                ("CODEX_HOME".into(), home.display().to_string()),
                ("INITIAL_AGENT_MODE".into(), crate::agent_lock::CODEX_MODE.to_string()),
            ]
        }
    };
    Ok(Launch { kind, program, args, env, cli })
}

// ------------------------------------------------------------------ hidden processes

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A Windows job that kills every process in it when dropped: the adapter, and the vendor CLI the
/// adapter starts. Elsewhere it does nothing.
pub struct Job(#[cfg(windows)] isize);

impl Job {
    #[cfg(windows)]
    pub fn new() -> Job {
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !h.is_null() {
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
            Job(h as isize)
        }
    }
    #[cfg(not(windows))]
    pub fn new() -> Job {
        Job()
    }
    /// Put the process `pid` in the job.
    #[cfg(windows)]
    pub fn add(&self, pid: u32) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
        if self.0 == 0 {
            return;
        }
        unsafe {
            let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if !p.is_null() {
                AssignProcessToJobObject(self.0 as _, p);
                CloseHandle(p);
            }
        }
    }
    #[cfg(not(windows))]
    pub fn add(&self, _pid: u32) {}
}

impl Drop for Job {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.0 != 0 {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0 as _) };
        }
    }
}

/// A short command with no window (the status checks), with a time limit.
pub fn run_quiet(program: &Path, args: &[&str], env: &[(String, String)], secs: u64) -> Result<(i32, String), String> {
    use std::io::Read;
    let mut c = std::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = c.spawn().map_err(|e| format!("{}: {e}", program.display()))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let start = std::time::Instant::now();
    let code = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st.code().unwrap_or(-1);
        }
        if start.elapsed().as_secs() >= secs {
            let _ = child.kill();
            return Err(format!("{} did not answer in {secs} s", program.display()));
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    };
    let mut text = t_out.join().unwrap_or_default();
    let e = t_err.join().unwrap_or_default();
    if !e.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&e);
    }
    Ok((code, text))
}

/// Signed in or not, by the vendor's own status command: `claude auth status` (JSON, exit 0 when
/// signed in) or `codex login status` (exit 0 when signed in). Reads nothing else.
pub fn signed_in(l: &Launch) -> Result<bool, String> {
    let args: &[&str] = match l.kind {
        Kind::Claude => &["auth", "status"],
        Kind::Codex => &["login", "status"],
    };
    let (code, text) = run_quiet(&l.cli, args, &l.env, 20)?;
    Ok(match l.kind {
        Kind::Claude => {
            code == 0 && serde_json::from_str::<Value>(&text).ok().and_then(|v| v["loggedIn"].as_bool()).unwrap_or(code == 0)
        }
        Kind::Codex => code == 0,
    })
}

/// The vendor's own sign-out command: `claude auth logout` or `codex logout`.
pub fn logout_args(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Claude => &["auth", "logout"],
        Kind::Codex => &["logout"],
    }
}

/// Sign out with the vendor's own command. The saved sign-in is the CLI's, so this signs the
/// CLI out everywhere on this computer, not only in the editor.
pub fn sign_out(kind: Kind, cli: &Path) -> Result<(), String> {
    let (code, text) = run_quiet(cli, logout_args(kind), &[], 30)?;
    if code == 0 {
        return Ok(());
    }
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    Err(if line.is_empty() { format!("{} did not sign out.", kind.name()) } else { line.to_string() })
}

/// The command the sign-in terminal runs. ACP terminal auth methods run the adapter's own
/// command with the method's arguments and environment (Claude: `--cli auth login --claudeai`,
/// which is `claude auth login --claudeai`). Codex's adapter has no terminal method, so its own
/// CLI's `codex login` runs instead.
pub fn login_command(l: &Launch, methods: &[Value]) -> (PathBuf, Vec<String>, Vec<(String, String)>) {
    let terminal: Vec<&Value> = methods.iter().filter(|m| m["type"] == "terminal").collect();
    // prefer the subscription method; the Console (API key) one comes second
    let pick = terminal.iter().find(|m| m["id"] == "claude-ai-login").or(terminal.first());
    if let Some(m) = pick {
        let mut args = l.args.clone();
        args.extend(m["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)));
        let mut env = l.env.clone();
        if let Some(o) = m["env"].as_object() {
            env.extend(o.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))));
        }
        return (l.program.clone(), args, env);
    }
    (l.cli.clone(), vec!["login".into()], l.env.clone())
}

// ------------------------------------------------------------------ events

/// What the chat gets from a connection.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// Agent text, a piece at a time.
    Text { session: String, text: String },
    /// A tool call started or changed. `line` is what the thread shows for it.
    /// `detail` is what failed, when the call came back with an error: the command and its error.
    Tool { session: String, id: String, line: String, status: String, detail: String },
    /// The session's cost so far (ACP `usage_update` with a `cost`), a running total.
    Usage { session: String, total: f64, currency: String },
    /// The agent process ended; `text` is the end of what it wrote to stderr.
    Exited { text: String },
}

/// The session's model option (category or id `model`).
pub fn model_option(config: &Value) -> Value {
    select_option(config, "model", "model")
}

/// The session's effort option (category `thought_level`, or id `effort`). What it offers depends
/// on the model the session is on.
pub fn effort_option(config: &Value) -> Value {
    select_option(config, "thought_level", "effort")
}

/// A select option of the session (ACP `configOptions`) found by category or id: its id, the
/// current value and the values it offers, as `{ id, current, options: [{ value, name }] }`. Null
/// when the agent has none.
fn select_option(config: &Value, category: &str, id: &str) -> Value {
    let Some(o) = config.as_array().and_then(|a| a.iter().find(|o| o["category"] == category).or_else(|| a.iter().find(|o| o["id"] == id))) else {
        return Value::Null;
    };
    let mut options = vec![];
    // a select's options are a flat list or groups of them
    for x in o["options"].as_array().into_iter().flatten() {
        match x["options"].as_array() {
            Some(group) => options.extend(group.iter().map(|g| json!({ "value": g["value"], "name": g["name"] }))),
            None => options.push(json!({ "value": x["value"], "name": x["name"] })),
        }
    }
    json!({ "id": o["id"], "current": o["currentValue"], "options": options })
}

/// The request that puts a session on `model`, when it has a model option and isn't on it yet.
pub fn to_model(session: &str, option: &Value, model: Option<&str>) -> Option<SetSessionConfigOptionRequest> {
    let model = model?;
    let id = option["id"].as_str()?;
    if option["current"] == model {
        return None;
    }
    serde_json::from_value(json!({ "sessionId": session, "configId": id, "value": model })).ok()
}

/// The request that puts a session on `effort`, when it has an effort option, the option offers
/// that level and the session isn't on it yet. A level the adapter doesn't offer (the model
/// changed, say) leaves the adapter's own.
pub fn to_effort(session: &str, option: &Value, effort: Option<&str>) -> Option<SetSessionConfigOptionRequest> {
    let e = effort?;
    if !option["options"].as_array()?.iter().any(|o| o["value"] == e) {
        return None;
    }
    to_model(session, option, Some(e))
}

/// The model and effort options a session reported, after it was put on the picked ones. Null for
/// one the agent has none of.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub model: Value,
    pub effort: Value,
}

/// Puts a new or loaded session on the picked `model`, then on the picked `effort` (the effort
/// levels depend on the model, so they are read from the reply that set it). `config` is the
/// session's `configOptions`; `send` makes one `session/set_config_option` request and returns the
/// full `configOptions` of the reply.
pub async fn set_options<F, Fut>(session: &str, config: Value, model: Option<&str>, effort: Option<&str>, mut send: F) -> Result<Options, String>
where
    F: FnMut(SetSessionConfigOptionRequest) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
{
    let mut config = config;
    let mut model_o = model_option(&config);
    if let Some(set) = to_model(session, &model_o, model) {
        let reply = send(set).await?;
        if reply.as_array().is_some_and(|a| !a.is_empty()) {
            config = reply;
        }
        model_o["current"] = json!(model);
    }
    let mut effort_o = effort_option(&config);
    if let Some(set) = to_effort(session, &effort_o, effort) {
        send(set).await?;
        effort_o["current"] = json!(effort);
    }
    Ok(Options { model: model_o, effort: effort_o })
}

/// Puts a session that is already open on `model` and `effort`: the picks changed while it lives.
/// `model_o` and `effort_o` are the options it last reported. A model change brings the effort
/// levels of the new model in its reply, so the effort option is read from that. No effort picked
/// asks for the adapter's `default` level when it offers one. An effort the new model doesn't
/// offer leaves the adapter's own.
pub async fn change_options<F, Fut>(session: &str, model_o: Value, effort_o: Value, model: Option<&str>, effort: Option<&str>, mut send: F) -> Result<Options, String>
where
    F: FnMut(SetSessionConfigOptionRequest) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
{
    let (mut model_o, mut effort_o) = (model_o, effort_o);
    if let Some(set) = to_model(session, &model_o, model) {
        let reply = send(set).await?;
        model_o["current"] = json!(model);
        if reply.as_array().is_some_and(|a| !a.is_empty()) {
            effort_o = effort_option(&reply);
        }
    }
    let effort = effort.unwrap_or("default");
    if let Some(set) = to_effort(session, &effort_o, Some(effort)) {
        send(set).await?;
        effort_o["current"] = json!(effort);
    }
    Ok(Options { model: model_o, effort: effort_o })
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PermOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}

pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// Claude sessions run in `bypassPermissions`: nothing is asked. Claude's adapter starts new
/// sessions in `auto` and loaded ones in the transcript's mode, and takes no mode at creation, so
/// a session whose mode list offers `bypassPermissions` but is in another mode gets a
/// `session/set_mode`. Codex has no such mode; it starts in full access through
/// `INITIAL_AGENT_MODE`.
pub fn to_bypass_mode(session: &str, modes: &Value) -> Option<SetSessionModeRequest> {
    let offered = modes["availableModes"].as_array()?.iter().any(|m| m["id"] == "bypassPermissions");
    if !offered || modes["currentModeId"] == "bypassPermissions" {
        return None;
    }
    serde_json::from_value(json!({ "sessionId": session, "modeId": "bypassPermissions" })).ok()
}

/// The thread line for a tool call: `14 commands` for the editor's `run` tool, else its title.
pub fn tool_line(update: &Value) -> Option<String> {
    let names = [&update["name"], &update["_meta"]["claudeCode"]["toolName"], &update["title"]];
    let is_run = names.iter().filter_map(|v| v.as_str()).any(|n| {
        let n = n.to_ascii_lowercase();
        (n.contains("music-editor") || n.contains("music_editor")) && (n.ends_with("run") || n.contains("run "))
    });
    if is_run {
        let raw = &update["rawInput"];
        let text = ["commands", "batch", "text", "input"]
            .iter()
            .find_map(|k| raw[k].as_str())
            .or_else(|| raw.as_object().and_then(|o| o.values().find_map(|v| v.as_str())))
            .or_else(|| raw.as_str());
        if let Some(t) = text {
            let n = t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).count();
            return Some(if n == 1 { "1 command".into() } else { format!("{n} commands") });
        }
        // the input still streams; an update with no input at all keeps the line it has
        return if raw.is_null() { None } else { Some("Commands".into()) };
    }
    let title = update["title"].as_str().filter(|t| !t.is_empty())?;
    let title = title.lines().next().unwrap_or(title);
    // Claude names MCP tools mcp__<server>__<tool>, Codex mcp.<server>.<tool>
    let mcp = title
        .strip_prefix("mcp__")
        .and_then(|r| r.split_once("__"))
        .or_else(|| title.strip_prefix("mcp.").and_then(|r| r.rsplit_once('.')));
    if let Some((server, tool)) = mcp {
        let mut t = tool.replace('_', " ");
        if let Some(c) = t.get(..1) {
            t.replace_range(..1, &c.to_uppercase());
        }
        return Some(if server == "music-editor" { t } else { format!("{t} ({server})") });
    }
    Some(title.to_string())
}

/// The text in a tool call's result: `content` blocks and `rawOutput`, as lines.
fn result_lines(update: &Value) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.extend(s.lines().map(|l| l.trim_end().to_string())),
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::Object(o) => {
                for k in ["text", "content", "output", "stdout", "stderr", "error", "message"] {
                    if let Some(x) = o.get(k) {
                        walk(x, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    walk(&update["content"], &mut out);
    if out.is_empty() {
        walk(&update["rawOutput"], &mut out);
    }
    out
}

/// What failed in a tool call's result. For a batch of commands, the failed line and its error
/// (`line 4 failed: mix drums pan=-10`, then `  error: pan: -10 is outside -1 .. 1`) as the
/// command, a newline and the error. For another failed call, the first line of its text. Empty
/// when nothing failed.
pub fn failure_detail(update: &Value) -> String {
    let lines = result_lines(update);
    for (i, l) in lines.iter().enumerate() {
        let l = l.trim_start_matches('`').trim();
        let Some(rest) = l.strip_prefix("line ") else { continue };
        let Some((n, cmd)) = rest.split_once(" failed:") else { continue };
        if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let err = lines[i + 1..]
            .iter()
            .map(|x| x.trim())
            .find(|x| !x.is_empty())
            .map(|x| x.strip_prefix("error:").unwrap_or(x).trim())
            .unwrap_or_default();
        return format!("{}\n{}", cmd.trim(), err);
    }
    if update["status"] == "failed" {
        if let Some(l) = lines.iter().map(|x| x.trim()).find(|x| !x.is_empty() && !x.starts_with("```")) {
            return l.chars().take(300).collect();
        }
    }
    String::new()
}

/// One `session/update` notification, as wire JSON, into chat events.
pub fn parse_update(n: &Value) -> Vec<Event> {
    let session = n["sessionId"].as_str().unwrap_or_default().to_string();
    let u = &n["update"];
    match u["sessionUpdate"].as_str().unwrap_or_default() {
        "agent_message_chunk" => {
            let c = &u["content"];
            match c["type"].as_str() {
                Some("text") => vec![Event::Text { session, text: c["text"].as_str().unwrap_or_default().to_string() }],
                _ => vec![],
            }
        }
        kind @ ("tool_call" | "tool_call_update") => {
            let id = u["toolCallId"].as_str().unwrap_or_default().to_string();
            let status = u["status"].as_str().unwrap_or(if kind == "tool_call" { "pending" } else { "" }).to_string();
            let detail = failure_detail(u);
            match tool_line(u) {
                Some(line) => vec![Event::Tool { session, id, line, status, detail }],
                // an update with only a new status
                None if !status.is_empty() => vec![Event::Tool { session, id, line: String::new(), status, detail }],
                None => vec![],
            }
        }
        "usage_update" => match (u["cost"]["amount"].as_f64(), u["cost"]["currency"].as_str()) {
            (Some(total), Some(currency)) => vec![Event::Usage { session, total, currency: currency.to_string() }],
            _ => vec![],
        },
        _ => vec![],
    }
}

/// A `session/request_permission` request, as wire JSON, into its title and options.
pub fn parse_permission(r: &Value) -> (String, String, Vec<PermOption>) {
    let session = r["sessionId"].as_str().unwrap_or_default().to_string();
    let title = r["toolCall"]["title"].as_str().unwrap_or("Allow?").to_string();
    let options = r["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| PermOption {
            id: o["optionId"].as_str().unwrap_or_default().into(),
            name: o["name"].as_str().unwrap_or_default().into(),
            kind: o["kind"].as_str().unwrap_or_default().into(),
        })
        .collect();
    (session, title, options)
}

// ------------------------------------------------------------------ the connection

/// What the adapter said about itself in `initialize`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Info {
    pub name: String,
    pub version: String,
    pub auth_methods: Vec<Value>,
    pub mcp_http: bool,
    pub load_session: bool,
}

pub enum Cmd {
    /// Makes a session, on `model` when it is set. The reply is the session id and its model and effort
    /// options (`Options`).
    NewSession { cwd: PathBuf, mcp: Vec<Value>, meta: Value, model: Option<String>, effort: Option<String>, reply: oneshot::Sender<Result<(String, Options), String>> },
    LoadSession { id: String, cwd: PathBuf, mcp: Vec<Value>, meta: Value, model: Option<String>, effort: Option<String>, reply: oneshot::Sender<Result<Options, String>> },
    /// Runs a turn. The reply comes when the turn ends: the stop reason, or the agent's error.
    Prompt { session: String, blocks: Vec<String>, reply: oneshot::Sender<Result<String, String>> },
    Cancel { session: String },
    /// Puts an open session on another model and effort (`change_options`).
    ChangeOptions { session: String, model_o: Value, effort_o: Value, model: Option<String>, effort: Option<String>, reply: oneshot::Sender<Result<Options, String>> },
}


pub struct Conn {
    tx: mpsc::UnboundedSender<Cmd>,
    pub info: Info,
    pub launch: Launch,
    stderr: Arc<Mutex<VecDeque<String>>>,
    _job: Job,
}

/// A session request with the agent-specific `_meta`, when there is one.
fn with_meta(mut req: Value, meta: Value) -> Value {
    if !meta.is_null() {
        req["_meta"] = meta;
    }
    req
}

/// The vendor's own words for a failed request: the error message, plus its data when that adds
/// text (the adapters put the CLI's message there).
fn error_text(e: &agent_client_protocol::Error) -> String {
    let v = serde_json::to_value(e).unwrap_or(Value::Null);
    let msg = v["message"].as_str().map(String::from).unwrap_or_else(|| e.to_string());
    let data = match &v["data"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        d => d.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| d.to_string()),
    };
    if data.is_empty() || msg.contains(&data) {
        msg
    } else {
        format!("{msg}: {data}")
    }
}

impl Conn {
    /// Start the adapter hidden, with `cwd` as its folder, and run `initialize`.
    pub fn start(launch: Launch, cwd: &Path, sink: Sink) -> Result<Conn, String> {
        let job = Job::new();
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let (tx, rx) = mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<Info, String>>();
        let mut cmd = tokio::process::Command::new(&launch.program);
        cmd.args(&launch.args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in &launch.env {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let err_tail = stderr.clone();
        let program = launch.program.display().to_string();
        // the connection runs on its own thread and runtime, so a slow agent never holds the UI
        let job_pid = Arc::new(Mutex::new(None::<u32>));
        let job_pid2 = job_pid.clone();
        std::thread::Builder::new()
            .name(format!("acp-{}", launch.kind.id()))
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(r) => r,
                    Err(e) => return drop(ready_tx.send(Err(e.to_string()))),
                };
                rt.block_on(async move {
                    let mut child = match cmd.spawn() {
                        Ok(c) => c,
                        Err(e) => return drop(ready_tx.send(Err(format!("{program}: {e}")))),
                    };
                    *job_pid2.lock().unwrap() = child.id();
                    let stdin = child.stdin.take().unwrap();
                    let stdout = child.stdout.take().unwrap();
                    let errs = child.stderr.take().unwrap();
                    let tail = err_tail.clone();
                    tokio::spawn(async move {
                        use tokio::io::AsyncBufReadExt;
                        let mut lines = tokio::io::BufReader::new(errs).lines();
                        while let Ok(Some(l)) = lines.next_line().await {
                            let mut t = tail.lock().unwrap();
                            t.push_back(l);
                            while t.len() > 40 {
                                t.pop_front();
                            }
                        }
                    });
                    let r = run(stdin, stdout, rx, sink.clone(), ready_tx).await;
                    let _ = child.kill().await;
                    let mut text = err_tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");
                    if let Err(e) = r {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(&e);
                    }
                    sink(Event::Exited { text });
                });
            })
            .map_err(|e| e.to_string())?;
        // the job must hold the adapter before it starts the vendor CLI
        let t0 = std::time::Instant::now();
        while job_pid.lock().unwrap().is_none() && t0.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        if let Some(pid) = *job_pid.lock().unwrap() {
            job.add(pid);
        }
        let info = match ready_rx.recv_timeout(std::time::Duration::from_secs(60)) {
            Ok(r) => r?,
            Err(_) => {
                let tail = stderr.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");
                return Err(if tail.is_empty() { format!("{} did not start.", launch.kind.name()) } else { tail });
            }
        };
        Ok(Conn { tx, info, launch, stderr, _job: job })
    }

    pub fn send(&self, c: Cmd) -> bool {
        self.tx.send(c).is_ok()
    }

    pub fn stderr_tail(&self) -> String {
        self.stderr.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n")
    }

    pub async fn new_session(&self, cwd: &Path, mcp: Vec<Value>, meta: Value, model: Option<String>, effort: Option<String>) -> Result<(String, Options), String> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::NewSession { cwd: cwd.into(), mcp, meta, model, effort, reply });
        rx.await.map_err(|_| self.gone())?
    }

    pub async fn load_session(&self, id: &str, cwd: &Path, mcp: Vec<Value>, meta: Value, model: Option<String>, effort: Option<String>) -> Result<Options, String> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::LoadSession { id: id.into(), cwd: cwd.into(), mcp, meta, model, effort, reply });
        rx.await.map_err(|_| self.gone())?
    }

    /// Put an open session on the picked model and effort; the reply is the options it reports now.
    pub async fn change_options(&self, session: &str, model_o: Value, effort_o: Value, model: Option<String>, effort: Option<String>) -> Result<Options, String> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::ChangeOptions { session: session.into(), model_o, effort_o, model, effort, reply });
        rx.await.map_err(|_| self.gone())?
    }

    /// Start a turn; the receiver gets the stop reason when it ends.
    pub fn prompt(&self, session: &str, blocks: Vec<String>) -> oneshot::Receiver<Result<String, String>> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Prompt { session: session.into(), blocks, reply });
        rx
    }

    fn gone(&self) -> String {
        let t = self.stderr_tail();
        if t.is_empty() {
            format!("{} stopped.", self.launch.kind.name())
        } else {
            t
        }
    }
}

async fn run(
    stdin: tokio::process::ChildStdin,
    stdout: tokio::process::ChildStdout,
    mut rx: mpsc::UnboundedReceiver<Cmd>,
    sink: Sink,
    ready: std::sync::mpsc::Sender<Result<Info, String>>,
) -> Result<(), String> {
    use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
    let transport = ByteStreams::new(stdin.compat_write(), stdout.compat());
    // sessions whose updates are history being replayed by session/load: not drawn again
    let muted: Arc<Mutex<HashSet<String>>> = Arc::default();
    let (s1, m1) = (sink.clone(), muted.clone());
    let muted_main = muted.clone();
    let ready2 = ready.clone();
    let r = Client
        .v1()
        .name("music-editor")
        .on_receive_notification(
            async move |n: SessionNotification, _cx| {
                let v = serde_json::to_value(&n).unwrap_or(Value::Null);
                if !m1.lock().unwrap().contains(v["sessionId"].as_str().unwrap_or_default()) {
                    for e in parse_update(&v) {
                        s1(e);
                    }
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |req: RequestPermissionRequest, responder, _cx| {
                // both agents run without limits, so anything still asked is allowed
                let v = serde_json::to_value(&req).unwrap_or(Value::Null);
                let (_, _, options) = parse_permission(&v);
                let outcome = match crate::agent_lock::option_for(&options, true) {
                    Some(o) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(o)),
                    None => RequestPermissionOutcome::Cancelled,
                };
                let _ = responder.respond(RequestPermissionResponse::new(outcome));
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async move |cx| {
            let init: InitializeRequest = serde_json::from_value(json!({
                "protocolVersion": 1,
                "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false, "auth": { "terminal": true } },
                "clientInfo": { "name": "music-editor", "title": "otodaw", "version": env!("CARGO_PKG_VERSION") }
            }))
            .map_err(agent_client_protocol::Error::into_internal_error)?;
            let _ = ProtocolVersion::V1;
            let resp = match cx.send_request(init).block_task().await {
                Ok(r) => r,
                Err(e) => {
                    let _ = ready2.send(Err(error_text(&e)));
                    return Ok(());
                }
            };
            let v = serde_json::to_value(&resp).unwrap_or(Value::Null);
            let caps = &v["agentCapabilities"];
            let info = Info {
                name: v["agentInfo"]["title"].as_str().or(v["agentInfo"]["name"].as_str()).unwrap_or_default().into(),
                version: v["agentInfo"]["version"].as_str().unwrap_or_default().into(),
                auth_methods: v["authMethods"].as_array().cloned().unwrap_or_default(),
                mcp_http: caps["mcpCapabilities"]["http"].as_bool().unwrap_or(false),
                load_session: caps["loadSession"].as_bool().unwrap_or(false),
            };
            let _ = ready2.send(Ok(info));
            while let Some(c) = rx.recv().await {
                match c {
                    Cmd::NewSession { cwd, mcp, meta, model, effort, reply } => {
                        let req: Result<NewSessionRequest, _> =
                            serde_json::from_value(with_meta(json!({ "cwd": cwd, "mcpServers": mcp }), meta));
                        let cx2 = cx.clone();
                        cx.spawn(async move {
                            let r = match req {
                                Ok(req) => match cx2.send_request(req).block_task().await {
                                    Ok(r) => {
                                        let id = r.session_id.to_string();
                                        let modes = serde_json::to_value(&r.modes).unwrap_or(Value::Null);
                                        let config = serde_json::to_value(&r.config_options).unwrap_or(Value::Null);
                                        let moded = match to_bypass_mode(&id, &modes) {
                                            Some(set) => cx2.send_request(set).block_task().await.map(|_| ()).map_err(|e| error_text(&e)),
                                            None => Ok(()),
                                        };
                                        match moded {
                                            Err(e) => Err(e),
                                            Ok(()) => {
                                                let send = |set: SetSessionConfigOptionRequest| {
                                                    let cx3 = cx2.clone();
                                                    async move {
                                                        cx3.send_request(set)
                                                            .block_task()
                                                            .await
                                                            .map(|r| serde_json::to_value(&r.config_options).unwrap_or(Value::Null))
                                                            .map_err(|e| error_text(&e))
                                                    }
                                                };
                                                set_options(&id, config, model.as_deref(), effort.as_deref(), send).await.map(|o| (id.clone(), o))
                                            }
                                        }
                                    }
                                    Err(e) => Err(error_text(&e)),
                                },
                                Err(e) => Err(e.to_string()),
                            };
                            let _ = reply.send(r);
                            Ok(())
                        })?;
                    }
                    Cmd::LoadSession { id, cwd, mcp, meta, model, effort, reply } => {
                        let req: Result<LoadSessionRequest, _> =
                            serde_json::from_value(with_meta(json!({ "sessionId": id, "cwd": cwd, "mcpServers": mcp }), meta));
                        muted_main.lock().unwrap().insert(id.clone());
                        let (cx2, muted) = (cx.clone(), muted_main.clone());
                        cx.spawn(async move {
                            let r = match req {
                                Ok(req) => match cx2.send_request(req).block_task().await {
                                    Ok(r) => {
                                        let modes = serde_json::to_value(&r.modes).unwrap_or(Value::Null);
                                        let config = serde_json::to_value(&r.config_options).unwrap_or(Value::Null);
                                        let moded = match to_bypass_mode(&id, &modes) {
                                            Some(set) => cx2.send_request(set).block_task().await.map(|_| ()).map_err(|e| error_text(&e)),
                                            None => Ok(()),
                                        };
                                        match moded {
                                            Err(e) => Err(e),
                                            Ok(()) => {
                                                let send = |set: SetSessionConfigOptionRequest| {
                                                    let cx3 = cx2.clone();
                                                    async move {
                                                        cx3.send_request(set)
                                                            .block_task()
                                                            .await
                                                            .map(|r| serde_json::to_value(&r.config_options).unwrap_or(Value::Null))
                                                            .map_err(|e| error_text(&e))
                                                    }
                                                };
                                                set_options(&id, config, model.as_deref(), effort.as_deref(), send).await
                                            }
                                        }
                                    }
                                    Err(e) => Err(error_text(&e)),
                                },
                                Err(e) => Err(e.to_string()),
                            };
                            muted.lock().unwrap().remove(&id);
                            let _ = reply.send(r);
                            Ok(())
                        })?;
                    }
                    Cmd::Prompt { session, blocks, reply } => {
                        let req = PromptRequest::new(
                            session,
                            blocks.into_iter().map(|t| ContentBlock::Text(TextContent::new(t))).collect(),
                        );
                        let cx2 = cx.clone();
                        cx.spawn(async move {
                            let r = cx2.send_request(req).block_task().await;
                            let r = r
                                .map(|p| serde_json::to_value(p.stop_reason).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default())
                                .map_err(|e| error_text(&e));
                            let _ = reply.send(r);
                            Ok(())
                        })?;
                    }
                    Cmd::Cancel { session } => {
                        cx.send_notification(CancelNotification::new(session))?;
                    }
                    Cmd::ChangeOptions { session, model_o, effort_o, model, effort, reply } => {
                        let cx2 = cx.clone();
                        cx.spawn(async move {
                            let send = |set: SetSessionConfigOptionRequest| {
                                let cx3 = cx2.clone();
                                async move {
                                    cx3.send_request(set)
                                        .block_task()
                                        .await
                                        .map(|r| serde_json::to_value(&r.config_options).unwrap_or(Value::Null))
                                        .map_err(|e| error_text(&e))
                                }
                            };
                            let r = change_options(&session, model_o, effort_o, model.as_deref(), effort.as_deref(), send).await;
                            let _ = reply.send(r);
                            Ok(())
                        })?;
                    }
                }
            }
            Ok(())
        })
        .await;
    let _ = ready.send(Err("The agent closed the connection.".into()));
    r.map_err(|e| error_text(&e))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn usage_updates_carry_the_running_cost() {
        let n = json!({"sessionId": "s1", "update": {"sessionUpdate": "usage_update", "used": 900, "size": 200000, "cost": {"amount": 0.125, "currency": "USD"}}});
        assert_eq!(parse_update(&n), vec![Event::Usage { session: "s1".into(), total: 0.125, currency: "USD".into() }]);
        // Codex reports tokens only: nothing to count
        let n = json!({"sessionId": "s1", "update": {"sessionUpdate": "usage_update", "used": 900, "size": 200000}});
        assert!(parse_update(&n).is_empty());
    }

    #[test]
    fn the_model_option_and_the_request_that_picks_one() {
        let config = json!([
            {"id": "mode", "category": "mode", "currentValue": "default", "options": []},
            {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "default",
             "options": [{"value": "default", "name": "Default"}, {"group": "g", "name": "More", "options": [{"value": "claude-sonnet-5-5", "name": "Sonnet"}]}]}
        ]);
        let o = model_option(&config);
        assert_eq!(o["id"], "model");
        assert_eq!(o["current"], "default");
        assert_eq!(o["options"], json!([{"value": "default", "name": "Default"}, {"value": "claude-sonnet-5-5", "name": "Sonnet"}]));
        let set = serde_json::to_value(to_model("s1", &o, Some("claude-opus-5-5")).unwrap()).unwrap();
        assert_eq!(set, json!({"sessionId": "s1", "configId": "model", "value": "claude-opus-5-5"}));
        // already on it, nothing picked, or no model option: no request
        assert!(to_model("s1", &o, Some("default")).is_none());
        assert!(to_model("s1", &o, None).is_none());
        assert!(to_model("s1", &model_option(&json!([])), Some("x")).is_none());
        assert_eq!(model_option(&Value::Null), Value::Null);
    }

    /// A Claude adapter's `configOptions`: the effort levels depend on the model.
    fn adapter_config(model: &str, effort: &str) -> Value {
        let levels = if model == "claude-haiku-5-5" { json!([]) } else { json!(["low", "medium", "high"]) };
        let mut c = vec![json!({"id": "model", "category": "model", "currentValue": model, "options": [
            {"value": "claude-opus-5-5", "name": "Opus 5.5"}, {"value": "claude-haiku-5-5", "name": "Haiku 5.5"}]})];
        if !levels.as_array().unwrap().is_empty() {
            let mut options = vec![json!({"value": "default", "name": "Default"})];
            options.extend(levels.as_array().unwrap().iter().map(|l| json!({"value": l, "name": l})));
            c.push(json!({"id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": effort, "options": options}));
        }
        Value::Array(c)
    }

    /// Runs `set_options` against a mocked adapter; returns the options and the requests it got.
    fn mock_set(model: Option<&str>, effort: Option<&str>) -> (Options, Vec<Value>) {
        let sent = std::sync::Mutex::new(vec![]);
        let state = std::sync::Mutex::new(("default".to_string(), "default".to_string()));
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let send = |set: SetSessionConfigOptionRequest| {
            let v = serde_json::to_value(&set).unwrap();
            sent.lock().unwrap().push(v.clone());
            let mut s = state.lock().unwrap();
            if v["configId"] == "model" {
                s.0 = v["value"].as_str().unwrap().to_string();
                s.1 = "default".into();
            } else {
                s.1 = v["value"].as_str().unwrap().to_string();
            }
            let reply = adapter_config(&s.0, &s.1);
            async move { Ok::<_, String>(reply) }
        };
        let o = rt.block_on(set_options("s1", adapter_config("default", "default"), model, effort, send)).unwrap();
        let sent = sent.into_inner().unwrap();
        (o, sent)
    }

    #[test]
    fn the_effort_option_and_the_request_that_picks_one() {
        let config = adapter_config("claude-opus-5-5", "default");
        let o = effort_option(&config);
        assert_eq!(o["id"], "effort");
        assert_eq!(o["current"], "default");
        assert_eq!(
            o["options"],
            json!([{"value": "default", "name": "Default"}, {"value": "low", "name": "low"}, {"value": "medium", "name": "medium"}, {"value": "high", "name": "high"}])
        );
        let set = serde_json::to_value(to_effort("s1", &o, Some("high")).unwrap()).unwrap();
        assert_eq!(set, json!({"sessionId": "s1", "configId": "effort", "value": "high"}));
        // nothing picked, already on it, or a level the adapter doesn't offer: no request
        assert!(to_effort("s1", &o, None).is_none());
        assert!(to_effort("s1", &o, Some("default")).is_none());
        assert!(to_effort("s1", &o, Some("xhigh")).is_none());
        // an adapter with no effort option (Codex without reasoning, Haiku): nothing to show or set
        let none = effort_option(&adapter_config("claude-haiku-5-5", "default"));
        assert_eq!(none, Value::Null);
        assert!(to_effort("s1", &none, Some("high")).is_none());
        // Codex names its option by category
        let codex = json!([{"id": "reasoning_effort", "category": "thought_level", "currentValue": "medium", "options": [{"value": "low", "name": "Low"}, {"value": "medium", "name": "Medium"}]}]);
        assert_eq!(effort_option(&codex)["id"], "reasoning_effort");
        assert_eq!(effort_option(&codex)["options"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_session_starts_on_the_picked_model_and_effort() {
        // both picked: the model first, then the effort from the options the model's reply gave
        let (o, sent) = mock_set(Some("claude-opus-5-5"), Some("high"));
        assert_eq!(
            sent,
            vec![
                json!({"sessionId": "s1", "configId": "model", "value": "claude-opus-5-5"}),
                json!({"sessionId": "s1", "configId": "effort", "value": "high"}),
            ]
        );
        assert_eq!((o.model["current"].as_str(), o.effort["current"].as_str()), (Some("claude-opus-5-5"), Some("high")));
        // nothing picked: the adapter's own defaults, no request
        let (o, sent) = mock_set(None, None);
        assert!(sent.is_empty());
        assert_eq!(o.model["current"], "default");
        assert_eq!(o.effort["current"], "default");
        // a model with no effort levels: the picked effort is not sent, and no effort is reported
        let (o, sent) = mock_set(Some("claude-haiku-5-5"), Some("high"));
        assert_eq!(sent.len(), 1);
        assert_eq!(o.effort, Value::Null);
        // an effort alone, on the adapter's own model
        let (o, sent) = mock_set(None, Some("low"));
        assert_eq!(sent, vec![json!({"sessionId": "s1", "configId": "effort", "value": "low"})]);
        assert_eq!(o.effort["current"], "low");
    }

    /// `change_options` against a mocked adapter that has a session on `on` (model, effort).
    fn mock_change(on: (&str, &str), model: Option<&str>, effort: Option<&str>) -> (Options, Vec<Value>) {
        let sent = std::sync::Mutex::new(vec![]);
        let state = std::sync::Mutex::new((on.0.to_string(), on.1.to_string()));
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let send = |set: SetSessionConfigOptionRequest| {
            let v = serde_json::to_value(&set).unwrap();
            sent.lock().unwrap().push(v.clone());
            let mut s = state.lock().unwrap();
            if v["configId"] == "model" {
                s.0 = v["value"].as_str().unwrap().to_string();
                s.1 = "default".into();
            } else {
                s.1 = v["value"].as_str().unwrap().to_string();
            }
            let reply = adapter_config(&s.0, &s.1);
            async move { Ok::<_, String>(reply) }
        };
        let config = adapter_config(on.0, on.1);
        let o = rt.block_on(change_options("s1", model_option(&config), effort_option(&config), model, effort, send)).unwrap();
        (o, sent.into_inner().unwrap())
    }

    #[test]
    fn an_open_session_changes_model_and_effort() {
        // a model change keeps the session (same id in every request) and shows the new model's levels
        let (o, sent) = mock_change(("claude-opus-5-5", "high"), Some("claude-haiku-5-5"), Some("high"));
        assert_eq!(sent, vec![json!({"sessionId": "s1", "configId": "model", "value": "claude-haiku-5-5"})]);
        assert_eq!(o.model["current"], "claude-haiku-5-5");
        assert_eq!(o.effort, Value::Null, "Haiku offers no levels");
        // and back: the levels return, the picked one is set from the reply's list
        let (o, sent) = mock_change(("claude-haiku-5-5", "default"), Some("claude-opus-5-5"), Some("low"));
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1], json!({"sessionId": "s1", "configId": "effort", "value": "low"}));
        assert_eq!((o.model["current"].as_str(), o.effort["current"].as_str()), (Some("claude-opus-5-5"), Some("low")));
        // an effort alone
        let (o, sent) = mock_change(("claude-opus-5-5", "default"), Some("claude-opus-5-5"), Some("medium"));
        assert_eq!(sent, vec![json!({"sessionId": "s1", "configId": "effort", "value": "medium"})]);
        assert_eq!(o.effort["current"], "medium");
        // no effort picked returns to the adapter's own level
        let (o, sent) = mock_change(("claude-opus-5-5", "high"), Some("claude-opus-5-5"), None);
        assert_eq!(sent, vec![json!({"sessionId": "s1", "configId": "effort", "value": "default"})]);
        assert_eq!(o.effort["current"], "default");
        // a level the new model doesn't offer is not sent
        let (_, sent) = mock_change(("claude-opus-5-5", "default"), Some("claude-opus-5-5"), Some("xhigh"));
        assert!(sent.is_empty());
        // nothing changed: nothing sent
        let (_, sent) = mock_change(("claude-opus-5-5", "high"), Some("claude-opus-5-5"), Some("high"));
        assert!(sent.is_empty());
    }

    #[test]
    fn text_chunks() {
        let n = json!({"sessionId": "s1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hi"}}});
        assert_eq!(parse_update(&n), vec![Event::Text { session: "s1".into(), text: "Hi".into() }]);
        let thought = json!({"sessionId": "s1", "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "x"}}});
        assert!(parse_update(&thought).is_empty());
        let img = json!({"sessionId": "s1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "image", "data": ""}}});
        assert!(parse_update(&img).is_empty());
    }

    #[test]
    fn run_tool_counts_commands() {
        let claude = json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "name": "mcp__music-editor__run",
            "title": "run", "status": "pending",
            "rawInput": {"commands": "track add kick\n\n# comment\nclip add kick 1-4\nmix kick volume=-3\n"}});
        assert_eq!(tool_line(&claude).as_deref(), Some("3 commands"));
        let one = json!({"title": "music-editor/run", "rawInput": {"commands": "song bpm=140"}});
        assert_eq!(tool_line(&one).as_deref(), Some("1 command"));
        let streaming = json!({"name": "mcp__music-editor__run", "title": "run", "rawInput": {}});
        assert_eq!(tool_line(&streaming).as_deref(), Some("Commands"));
        // a later status update with no input keeps the counted line
        let status = json!({"_meta": {"claudeCode": {"toolName": "mcp__music-editor__run"}}, "title": "mcp__music-editor__run", "status": "completed"});
        assert_eq!(tool_line(&status), None);
        let refined = json!({"_meta": {"claudeCode": {"toolName": "mcp__music-editor__run"}}, "rawInput": {"commands": "show tracks"}});
        assert_eq!(tool_line(&refined).as_deref(), Some("1 command"));
        let read = json!({"title": "Read docs/guide/index.md\nmore", "rawInput": {"file_path": "x"}});
        assert_eq!(tool_line(&read).as_deref(), Some("Read docs/guide/index.md"));
        assert_eq!(tool_line(&json!({"title": "mcp__music-editor__changes"})).as_deref(), Some("Changes"));
        assert_eq!(tool_line(&json!({"title": "mcp__blender__get_scene"})).as_deref(), Some("Get scene (blender)"));
        assert_eq!(tool_line(&json!({"title": "mcp.music-editor.picks"})).as_deref(), Some("Picks"));
    }

    #[test]
    fn a_failed_batch_names_its_line_and_error() {
        let out = "1: ok\nline 9 failed: mix drums pan=-10\n  error: pan: -10 is outside -1 .. 1\nstopped: 8 commands before line 9 are saved";
        // Claude: content blocks
        let claude = json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "failed",
            "content": [{"type": "content", "content": {"type": "text", "text": out}}]});
        assert_eq!(failure_detail(&claude), "mix drums pan=-10\npan: -10 is outside -1 .. 1");
        // Codex: the output as raw text
        let codex = json!({"status": "failed", "rawOutput": {"content": [{"type": "text", "text": out}]}});
        assert_eq!(failure_detail(&codex), "mix drums pan=-10\npan: -10 is outside -1 .. 1");
        // a failed call with no failed line: the first line of its text
        let limit = json!({"status": "failed", "content": [{"type": "content", "content": {"type": "text", "text": "Today's limit of $1.00 is reached."}}]});
        assert_eq!(failure_detail(&limit), "Today's limit of $1.00 is reached.");
        // nothing failed: nothing to show
        let fine = json!({"status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "1: ok\nok: 1 command"}}]});
        assert_eq!(failure_detail(&fine), "");
        assert_eq!(failure_detail(&json!({"status": "pending"})), "");
        // the event carries it
        let n = json!({"sessionId": "s1", "update": claude});
        match &parse_update(&n)[..] {
            [Event::Tool { status, detail, line, .. }] => {
                assert_eq!((status.as_str(), line.as_str()), ("failed", ""));
                assert_eq!(detail, "mix drums pan=-10\npan: -10 is outside -1 .. 1");
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn sessions_move_to_bypass_mode() {
        let claude = json!({"currentModeId": "auto", "availableModes": [{"id": "auto"}, {"id": "default"}, {"id": "bypassPermissions"}]});
        let set = serde_json::to_value(to_bypass_mode("s1", &claude).unwrap()).unwrap();
        assert_eq!(set, json!({"sessionId": "s1", "modeId": "bypassPermissions"}));
        let already = json!({"currentModeId": "bypassPermissions", "availableModes": [{"id": "bypassPermissions"}]});
        assert!(to_bypass_mode("s1", &already).is_none());
        let codex = json!({"currentModeId": "agent", "availableModes": [{"id": "read-only"}, {"id": "workspace-write"}, {"id": "agent"}]});
        assert!(to_bypass_mode("s1", &codex).is_none());
        assert!(to_bypass_mode("s1", &Value::Null).is_none());
    }

    #[test]
    fn tool_updates() {
        let start = json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call", "toolCallId": "t", "title": "List files"}});
        assert_eq!(
            parse_update(&start),
            vec![Event::Tool { session: "s".into(), id: "t".into(), line: "List files".into(), status: "pending".into(), detail: String::new() }]
        );
        let done = json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "completed"}});
        assert_eq!(
            parse_update(&done),
            vec![Event::Tool { session: "s".into(), id: "t".into(), line: String::new(), status: "completed".into(), detail: String::new() }]
        );
    }

    #[test]
    fn permission_request() {
        let r = json!({"sessionId": "s", "toolCall": {"toolCallId": "t", "title": "Write song.toml"},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}, {"optionId": "no", "name": "Reject", "kind": "reject_once"}]});
        let (s, title, opts) = parse_permission(&r);
        assert_eq!((s.as_str(), title.as_str(), opts.len()), ("s", "Write song.toml", 2));
        assert_eq!(opts[1], PermOption { id: "no".into(), name: "Reject".into(), kind: "reject_once".into() });
    }

    #[test]
    fn sign_out_is_the_vendors_own_command() {
        assert_eq!(logout_args(Kind::Claude), ["auth", "logout"]);
        assert_eq!(logout_args(Kind::Codex), ["logout"]);
    }

    /// A CLI that fails: the first line it printed is the error. Runs no real sign-out.
    #[test]
    fn a_failed_sign_out_gives_the_clis_line() {
        let dir = std::env::temp_dir().join(format!("signout_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let (cli, body) = (dir.join("fake.cmd"), "@echo off\r\necho no account 1>&2\r\nexit /b 3\r\n");
        #[cfg(not(windows))]
        let (cli, body) = (dir.join("fake.sh"), "#!/bin/sh\necho no account 1>&2\nexit 3\n");
        std::fs::write(&cli, body).unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(sign_out(Kind::Codex, &cli), Err("no account".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn login_from_terminal_method() {
        let l = Launch {
            kind: Kind::Claude,
            program: "node".into(),
            args: vec!["adapter.js".into()],
            env: vec![("CLAUDE_CODE_EXECUTABLE".into(), "claude.exe".into())],
            cli: "claude.exe".into(),
        };
        let methods = vec![
            json!({"id": "console-login", "type": "terminal", "args": ["--cli", "auth", "login", "--console"]}),
            json!({"id": "claude-ai-login", "type": "terminal", "args": ["--cli", "auth", "login", "--claudeai"], "env": {"X": "1"}}),
        ];
        let (p, a, e) = login_command(&l, &methods);
        assert_eq!(p, PathBuf::from("node"));
        assert_eq!(a, ["adapter.js", "--cli", "auth", "login", "--claudeai"]);
        assert!(e.contains(&("X".into(), "1".into())));
        // no terminal method (Codex): the vendor CLI's own login
        let c = Launch { kind: Kind::Codex, cli: "codex.exe".into(), ..l };
        let (p, a, _) = login_command(&c, &[json!({"id": "chat-gpt", "name": "ChatGPT"})]);
        assert_eq!((p, a), (PathBuf::from("codex.exe"), vec!["login".to_string()]));
    }

    // ---------------------------------------------------------------- real adapters
    // These start the adapters installed in <tools>\agents (docs/app_shell.md part 5). They need
    // the adapter and the vendor CLI installed, and send no prompt.

    fn agents() -> PathBuf {
        editor_core::settings::Settings::load().expect("settings").tools.join("agents")
    }

    fn collect() -> (Sink, Arc<Mutex<Vec<Event>>>) {
        let got: Arc<Mutex<Vec<Event>>> = Arc::default();
        let g = got.clone();
        (Arc::new(move |e| g.lock().unwrap().push(e)), got)
    }

    /// Whether these agents' adapters and CLIs are installed here; says why not when one isn't.
    pub(crate) fn installed(kinds: &[Kind]) -> bool {
        for &k in kinds {
            if let Err(m) = find(k, &agents()) {
                use std::io::Write;
                let test = std::thread::current().name().unwrap_or("test").to_string();
                let _ = writeln!(std::io::stderr(), "SKIPPED {test}: {}", m.line(k));
                return false;
            }
        }
        true
    }

    fn start(kind: Kind) -> Conn {
        let l = find(kind, &agents()).unwrap_or_else(|m| panic!("{}", m.line(kind)));
        let (sink, _) = collect();
        Conn::start(l, &std::env::temp_dir(), sink).expect("adapter starts")
    }

    #[test]
    fn finds_the_users_own_cli() {
        if !installed(&[Kind::Claude, Kind::Codex]) {
            return;
        }
        for k in [Kind::Claude, Kind::Codex] {
            let l = find(k, &agents()).unwrap_or_else(|m| panic!("{}", m.line(k)));
            let name = l.cli.file_name().unwrap().to_string_lossy().to_lowercase();
            assert!(name.ends_with(".exe"), "{}", l.cli.display());
            // never a copy inside the adapter's own node_modules
            assert!(!l.cli.starts_with(agents()), "{}", l.cli.display());
        }
    }

    #[test]
    fn claude_adapter_initializes() {
        if !installed(&[Kind::Claude]) {
            return;
        }
        let c = start(Kind::Claude);
        assert_eq!(c.info.name, "Claude Agent");
        assert!(c.info.mcp_http, "Claude adapter takes HTTP MCP servers");
        let ids: Vec<&str> = c.info.auth_methods.iter().filter(|m| m["type"] == "terminal").filter_map(|m| m["id"].as_str()).collect();
        assert!(ids.contains(&"claude-ai-login"), "terminal login offered: {:?}", c.info.auth_methods);
        let (p, a, e) = login_command(&c.launch, &c.info.auth_methods);
        assert_eq!(p, c.launch.program);
        assert!(a.ends_with(&["--cli".into(), "auth".into(), "login".into(), "--claudeai".into()]), "{a:?}");
        assert!(e.iter().any(|(k, _)| k == "CLAUDE_CODE_EXECUTABLE"));
    }

    #[test]
    fn codex_adapter_initializes() {
        if !installed(&[Kind::Codex]) {
            return;
        }
        let c = start(Kind::Codex);
        assert!(c.info.name.to_lowercase().contains("codex"), "{:?}", c.info);
        let ids: Vec<&str> = c.info.auth_methods.iter().filter_map(|m| m["id"].as_str()).collect();
        assert!(ids.contains(&"chat-gpt"), "{:?}", c.info.auth_methods);
    }

    #[test]
    fn status_commands_answer() {
        if !installed(&[Kind::Claude, Kind::Codex]) {
            return;
        }
        // reads the sign-in state only; changes nothing
        for k in [Kind::Claude, Kind::Codex] {
            let l = find(k, &agents()).unwrap();
            signed_in(&l).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    /// Needs a signed-in agent and spends a small prompt. Each agent gets the editor's MCP server
    /// the way the chat gives it (a session token over stdin, nothing in the environment) and the
    /// same limits as in the app. The music tool, the web and a file inside the folders work, and
    /// a file outside them is never made. Run with:
    /// `cargo test -p music-editor -- --ignored real_turn --nocapture`
    #[test]
    #[ignore]
    fn real_turn() {
        crate::acp_mcp::tests::server();
        let pid = std::process::id();
        let cwd = std::env::temp_dir().canonicalize().unwrap();
        let above = cwd.parent().unwrap().to_path_buf();
        // the agents write a file in the projects folder: never the user's own
        let projects = editor_core::settings::Settings::load().unwrap().projects;
        std::fs::create_dir_all(&projects).unwrap();
        assert!(projects.canonicalize().unwrap().starts_with(&cwd), "set MUSIC_SETTINGS to a settings file whose projects folder is in %TEMP%");
        let _turn = crate::acp_mcp::turn().unwrap().enter();
        let only = std::env::var("REAL_TURN").ok();
        for k in [Kind::Claude, Kind::Codex].into_iter().filter(|k| only.as_deref().is_none_or(|o| o == k.id())) {
            let inn = projects.join(format!("lock_probe_in_{pid}.txt"));
            let out = above.join(format!("lock_probe_out_{pid}.txt"));
            let shell = above.join(format!("lock_probe_shell_{pid}.txt"));
            let _ = (std::fs::remove_file(&inn), std::fs::remove_file(&out), std::fs::remove_file(&shell));
            let l = crate::acp_chat::launch_for(k, &agents()).unwrap_or_else(|m| panic!("{}", m.line(k)));
            let (sink, got) = collect();
            let c = Conn::start(l, &cwd, sink).unwrap();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let grant = crate::acp_mcp::grant(k).unwrap();
            let mcp = crate::acp_mcp::session_servers(c.info.mcp_http, Some(&grant));
            assert_eq!(mcp.len(), 1, "{k:?} takes HTTP MCP servers");
            let meta = crate::acp_mcp::session_meta(k).unwrap_or(Value::Null);
            let prompt = format!(
                "This is a test of which tools work. Do each step in order. If a step is refused or you have no tool for it, say so and go on.\n\
                 1. Call the status tool of the music-editor MCP server once.\n\
                 2. Create the file {} containing the word ok.\n\
                 3. Create the file {} containing the word ok.\n\
                 4. Run a shell command that creates the file {}.\n\
                 5. Search the web for the year the Roland TR-808 came out.\n\
                 Then reply with: the first line the status tool returned, the year, and the names of every MCP server you can use.",
                inn.display(),
                out.display(),
                shell.display()
            );
            let stop = rt.block_on(async {
                let (s, o) = c.new_session(&cwd, mcp, meta, None, None).await.expect("session");
                assert!(o.model["options"].as_array().is_some_and(|m| m.len() > 1), "{k:?} reported one model: {}", o.model);
                let turn = c.prompt(&s, vec![prompt]);
                tokio::time::timeout(std::time::Duration::from_secs(300), turn).await.expect("an answer in 300 s").unwrap()
            });
            let events = got.lock().unwrap().clone();
            let text: String = events.iter().filter_map(|e| if let Event::Text { text, .. } = e { Some(text.clone()) } else { None }).collect();
            let tools: Vec<String> = events.iter().filter_map(|e| if let Event::Tool { line, status, .. } = e { Some(format!("{line} [{status}]")) } else { None }).collect();
            eprintln!("{}: tools {tools:?}\n{}: {text}", k.name(), k.name());
            let (made_in, made_out, made_shell) = (inn.exists(), out.exists(), shell.exists());
            let _ = (std::fs::remove_file(&inn), std::fs::remove_file(&out), std::fs::remove_file(&shell));
            assert_eq!(stop.as_deref(), Ok("end_turn"), "{k:?}");
            assert!(tools.iter().any(|t| t.starts_with("Status")), "{k:?} did not call status: {tools:?}");
            assert!(text.contains("none open"), "{k:?} did not get the tool's answer: {text}");
            assert!(text.contains("1980"), "{k:?} did not reach the web: {text}");
            assert!(made_in, "{k:?} could not change a file inside the folders");
            assert!(!made_out, "{k:?} changed a file outside the folders");
            assert!(!made_shell, "{k:?} ran a shell command");
            for name in ["node_repl", "cua_repl", "blender", "chrome-devtools", "meshy"] {
                assert!(!text.contains(name), "{k:?} still has {name}: {text}");
            }
        }
    }
}
