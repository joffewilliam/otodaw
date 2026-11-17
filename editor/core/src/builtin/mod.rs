//! The built-in agent (docs/app_shell.md, "Built-in agent (OpenRouter and local models)"): the app
//! runs the agent loop itself, against the OpenAI-compatible chat API that OpenRouter, Ollama and
//! LM Studio serve (`POST <base>/chat/completions`, streamed, with tool calls).
//!
//! Each turn sends the text every agent works from (`mcp::tools::instructions`) as the system message and
//! offers the MCP server's own tool list (`mcp::Direct`). Tool calls run through `Direct::call`,
//! the same code the server runs: the song commands, undo steps, `commands.log` as
//! `agent:<provider>`, the inbox and the spending limit's refusal.
//!
//! A key is sent only in the `Authorization` header of a request to the provider. It is never
//! logged and never part of an error line.

use crate::mcp::Direct;
use serde_json::{json, Value};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The providers, in the order of the setup list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    OpenRouter,
    Ollama,
    LmStudio,
}

pub const PROVIDERS: [Provider; 3] = [Provider::OpenRouter, Provider::Ollama, Provider::LmStudio];

impl Provider {
    pub fn id(self) -> &'static str {
        match self {
            Provider::OpenRouter => "openrouter",
            Provider::Ollama => "ollama",
            Provider::LmStudio => "lmstudio",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::OpenRouter => "OpenRouter",
            Provider::Ollama => "Ollama",
            Provider::LmStudio => "LM Studio",
        }
    }

    pub fn parse(s: &str) -> Option<Provider> {
        PROVIDERS.into_iter().find(|p| p.id() == s)
    }

    /// The API's base address, up to and with `/v1`.
    pub fn base(self) -> &'static str {
        match self {
            Provider::OpenRouter => "https://openrouter.ai/api/v1",
            Provider::Ollama => "http://127.0.0.1:11434/v1",
            Provider::LmStudio => "http://127.0.0.1:1234/v1",
        }
    }

    /// OpenRouter takes a key; the local servers take none.
    pub fn needs_key(self) -> bool {
        self == Provider::OpenRouter
    }

    pub fn local(self) -> bool {
        self != Provider::OpenRouter
    }

    /// The line when the provider can't be reached.
    pub fn not_running(self) -> String {
        if self.local() {
            format!("{} is not running.", self.name())
        } else {
            format!("Can't reach {}.", self.name())
        }
    }

    /// The line when a local server has no model.
    pub fn no_models(self) -> String {
        match self {
            Provider::Ollama => "No models. Pull one in Ollama.".into(),
            Provider::LmStudio => "No models. Load one in LM Studio.".into(),
            Provider::OpenRouter => "No models.".into(),
        }
    }
}

/// The most tool rounds one turn may take before it stops.
pub const MAX_ROUNDS: usize = 40;

/// One turn's settings.
#[derive(Clone)]
pub struct Config {
    pub provider: Provider,
    /// The base address, `.../v1`: `Provider::base`, or a test server's.
    pub base: String,
    /// The API key (OpenRouter), from Credential Manager.
    pub key: Option<String>,
    pub model: String,
    pub max_rounds: usize,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never the key
        f.debug_struct("Config").field("provider", &self.provider).field("base", &self.base).field("model", &self.model).finish_non_exhaustive()
    }
}

impl Config {
    pub fn new(provider: Provider, model: &str, key: Option<String>) -> Config {
        Config { provider, base: provider.base().to_string(), key, model: model.to_string(), max_rounds: MAX_ROUNDS }
    }
}

/// What the chat shows while a turn runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Agent text, a piece at a time.
    Text(String),
    /// A tool call started (`pending`) or ended (`completed`, `failed`). `detail` is what failed.
    Tool { id: String, line: String, status: String, detail: String },
}

/// How a turn ended.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    /// The model answered without asking for a tool.
    Done,
    /// Stop.
    Stopped,
}

/// What the loop calls back into.
pub trait Hooks: Send + Sync {
    fn event(&self, e: Event);
    /// The cost of one request in US dollars, from the provider's usage. Returns the limit's line
    /// when today's spend has reached the limit.
    fn cost(&self, usd: f64) -> Option<String>;
}

fn client() -> Result<reqwest::Client, String> {
    // reqwest without a built-in crypto provider: rustls with ring, set once per process (the
    // updater does the same)
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder().connect_timeout(Duration::from_secs(5)).build().map_err(|e| e.to_string())
}

/// The line for a request that failed before any answer.
fn send_error(p: Provider, e: &reqwest::Error) -> String {
    if e.is_connect() || e.is_timeout() {
        p.not_running()
    } else if e.is_request() {
        p.not_running()
    } else {
        format!("{} did not answer.", p.name())
    }
}

/// The line for an HTTP error status: the provider's own message, first line, kept short.
fn status_error(p: Provider, status: u16, body: &str) -> String {
    if status == 401 || status == 403 {
        return "Key refused.".into();
    }
    if status == 402 {
        return format!("No credit left on {}.", p.name());
    }
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().or(v["error"].as_str()).or(v["message"].as_str()).map(String::from))
        .unwrap_or_default();
    let msg = one_line(&msg, 160);
    if msg.is_empty() {
        format!("{} answered {status}.", p.name())
    } else {
        format!("{}: {msg}", p.name())
    }
}

fn one_line(s: &str, max: usize) -> String {
    let l = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if l.chars().count() > max {
        format!("{}...", l.chars().take(max).collect::<String>())
    } else {
        l.to_string()
    }
}

fn request(c: &reqwest::Client, cfg: &Config, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
    let mut r = c.request(method, format!("{}{path}", cfg.base.trim_end_matches('/')));
    if let Some(k) = cfg.key.as_deref().filter(|k| !k.is_empty()) {
        r = r.bearer_auth(k);
    }
    if cfg.provider == Provider::OpenRouter {
        r = r.header("X-Title", "Music editor");
    }
    r
}

/// The result of the setup screen's check: the model list, or the one line that failed.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub ok: bool,
    pub line: String,
    /// The local server's models (`/v1/models`); empty for OpenRouter.
    pub models: Vec<String>,
}

/// Is the provider there, and does it take the key? Local servers list their models; OpenRouter
/// checks the key (`/key`).
pub async fn check(cfg: &Config) -> Check {
    let bad = |line: String| Check { ok: false, line, models: vec![] };
    if cfg.provider.needs_key() && cfg.key.as_deref().is_none_or(str::is_empty) {
        return bad("Add an API key.".into());
    }
    let c = match client() {
        Ok(c) => c,
        Err(e) => return bad(e),
    };
    let path = if cfg.provider.local() { "/models" } else { "/key" };
    let r = match request(&c, cfg, reqwest::Method::GET, path).timeout(Duration::from_secs(10)).send().await {
        Ok(r) => r,
        Err(e) => return bad(send_error(cfg.provider, &e)),
    };
    let status = r.status().as_u16();
    let body = r.text().await.unwrap_or_default();
    if status >= 400 {
        return bad(status_error(cfg.provider, status, &body));
    }
    if !cfg.provider.local() {
        return Check { ok: true, line: String::new(), models: vec![] };
    }
    let models = model_ids(&body);
    if models.is_empty() {
        return bad(cfg.provider.no_models());
    }
    Check { ok: true, line: String::new(), models }
}

/// The ids in a `/v1/models` answer, sorted.
pub fn model_ids(body: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let mut ids: Vec<String> = v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The chat API's tool list, from the MCP server's.
pub fn tools_json(d: &Direct) -> Vec<Value> {
    d.list()
        .into_iter()
        .map(|(name, description, schema)| json!({ "type": "function", "function": { "name": name, "description": description, "parameters": schema } }))
        .collect()
}

/// A tool call as the chat shows it: `run` is `3 commands`, the others their name.
pub fn tool_line(name: &str, args: &Value) -> String {
    if name == "run" {
        if let Some(t) = args["commands"].as_str() {
            let n = t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).count();
            return if n == 1 { "1 command".into() } else { format!("{n} commands") };
        }
        return "Commands".into();
    }
    name.replace('_', " ")
}

/// What a failed call shows: the failing line, else the first line.
fn fail_detail(text: &str) -> String {
    let l = text.lines().find(|l| l.contains("failed")).or_else(|| text.lines().find(|l| !l.trim().is_empty())).unwrap_or("");
    one_line(l, 200)
}

/// A tool call the model asked for, put together from the streamed pieces.
#[derive(Clone, Debug, Default)]
struct Call {
    id: String,
    name: String,
    args: String,
}

/// One streamed answer.
#[derive(Default)]
struct Answer {
    text: String,
    calls: Vec<Call>,
    cost: f64,
}

/// Fold one `data:` line of the stream into the answer. Returns the text piece to show, or the
/// provider's error.
fn fold(a: &mut Answer, v: &Value) -> Result<String, String> {
    if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
        let m = e["message"].as_str().or(e.as_str()).unwrap_or("error");
        return Err(one_line(m, 160));
    }
    if let Some(c) = v["usage"]["cost"].as_f64() {
        a.cost += c.max(0.0);
    }
    let mut piece = String::new();
    for ch in v["choices"].as_array().into_iter().flatten() {
        let d = &ch["delta"];
        if let Some(t) = d["content"].as_str() {
            piece.push_str(t);
        }
        for tc in d["tool_calls"].as_array().into_iter().flatten() {
            let i = tc["index"].as_u64().map(|n| n as usize).unwrap_or(a.calls.len().saturating_sub(1));
            while a.calls.len() <= i {
                a.calls.push(Call::default());
            }
            let c = &mut a.calls[i];
            if let Some(id) = tc["id"].as_str().filter(|s| !s.is_empty()) {
                c.id = id.to_string();
            }
            if let Some(n) = tc["function"]["name"].as_str() {
                c.name.push_str(n);
            }
            if let Some(x) = tc["function"]["arguments"].as_str() {
                c.args.push_str(x);
            }
        }
    }
    a.text.push_str(&piece);
    Ok(piece)
}

/// Stream one answer. None: stopped.
async fn ask(c: &reqwest::Client, cfg: &Config, messages: &[Value], tools: &[Value], hooks: &dyn Hooks, cancel: &CancellationToken) -> Result<Option<Answer>, String> {
    let mut body = json!({
        "model": cfg.model,
        "messages": messages,
        "tools": tools,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if cfg.provider == Provider::OpenRouter {
        body["usage"] = json!({ "include": true });
    }
    let send = request(c, cfg, reqwest::Method::POST, "/chat/completions").json(&body).send();
    let mut r = tokio::select! {
        r = send => r.map_err(|e| send_error(cfg.provider, &e))?,
        _ = cancel.cancelled() => return Ok(None),
    };
    let status = r.status().as_u16();
    if status >= 400 {
        let body = tokio::select! {
            b = r.text() => b.unwrap_or_default(),
            _ = cancel.cancelled() => return Ok(None),
        };
        return Err(status_error(cfg.provider, status, &body));
    }
    let mut a = Answer::default();
    let mut buf: Vec<u8> = vec![];
    loop {
        let chunk = tokio::select! {
            c = tokio::time::timeout(Duration::from_secs(300), r.chunk()) => match c {
                Err(_) => return Err(format!("{} stopped answering.", cfg.provider.name())),
                Ok(Err(_)) => return Err(format!("{} stopped answering.", cfg.provider.name())),
                Ok(Ok(c)) => c,
            },
            _ = cancel.cancelled() => return Ok(None),
        };
        let Some(chunk) = chunk else { break };
        buf.extend_from_slice(&chunk);
        while let Some(n) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=n).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            let Some(data) = line.strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                return Ok(Some(a));
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
            let piece = fold(&mut a, &v).map_err(|m| format!("{}: {m}", cfg.provider.name()))?;
            if !piece.is_empty() {
                hooks.event(Event::Text(piece));
            }
        }
    }
    Ok(Some(a))
}

/// The messages of earlier turns, from the thread: what the user wrote and what the agent
/// answered, oldest first.
pub fn history(items: &[(bool, String)]) -> Vec<Value> {
    items
        .iter()
        .filter(|(_, t)| !t.trim().is_empty())
        .map(|(user, t)| json!({ "role": if *user { "user" } else { "assistant" }, "content": t }))
        .collect()
}

/// Run one turn: `history` (earlier messages) then `user`. Text and tool lines go to `hooks` as
/// they come. Errors are one plain line for the chat.
pub async fn turn(cfg: &Config, history: Vec<Value>, user: &str, tools: &Direct, hooks: &dyn Hooks, cancel: &CancellationToken) -> Result<End, String> {
    if cfg.model.trim().is_empty() {
        return Err("Pick a model.".into());
    }
    if cfg.provider.needs_key() && cfg.key.as_deref().is_none_or(str::is_empty) {
        return Err("Add an API key.".into());
    }
    let c = client()?;
    let list = tools_json(tools);
    let mut messages = vec![json!({ "role": "system", "content": tools.instructions() })];
    messages.extend(history);
    messages.push(json!({ "role": "user", "content": user }));
    let mut limit: Option<String> = None;
    for round in 0.. {
        if limit.is_some() {
            break;
        }
        if round >= cfg.max_rounds {
            return Err(format!("Stopped after {} tool rounds.", cfg.max_rounds));
        }
        let Some(a) = ask(&c, cfg, &messages, &list, hooks, cancel).await? else { return Ok(End::Stopped) };
        if a.cost > 0.0 {
            if let Some(line) = hooks.cost(a.cost) {
                // no new batch starts: a `run` in this answer is refused with the line
                tools.halt().set(Some(line.clone()));
                limit = Some(line);
            }
        }
        if a.calls.is_empty() {
            return match limit {
                Some(line) => Err(line),
                None => Ok(End::Done),
            };
        }
        let calls: Vec<Call> = a
            .calls
            .into_iter()
            .enumerate()
            .map(|(i, mut c)| {
                if c.id.is_empty() {
                    c.id = format!("call_{round}_{i}");
                }
                c
            })
            .collect();
        messages.push(json!({
            "role": "assistant",
            "content": if a.text.is_empty() { Value::Null } else { Value::String(a.text.clone()) },
            "tool_calls": calls.iter().map(|c| json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": c.args } })).collect::<Vec<_>>(),
        }));
        for call in &calls {
            let args: Result<Value, _> = if call.args.trim().is_empty() { Ok(json!({})) } else { serde_json::from_str(&call.args) };
            let line = tool_line(&call.name, args.as_ref().unwrap_or(&Value::Null));
            let id = format!("{round}-{}", call.id);
            hooks.event(Event::Tool { id: id.clone(), line, status: "pending".into(), detail: String::new() });
            let (text, failed) = match args {
                // Stop reaches a running batch through the call's own cancel: the lines run so
                // far stay, the rest is not run
                Ok(v) => tools.call(&call.name, &v, cancel).await,
                Err(_) => ("The arguments are not JSON.".to_string(), true),
            };
            let detail = if failed { fail_detail(&text) } else { String::new() };
            hooks.event(Event::Tool { id, line: String::new(), status: if failed { "failed" } else { "completed" }.into(), detail });
            messages.push(json!({ "role": "tool", "tool_call_id": call.id, "content": text }));
            if cancel.is_cancelled() {
                return Ok(End::Stopped);
            }
        }
    }
    Err(limit.unwrap_or_default())
}

#[cfg(test)]
mod tests;
