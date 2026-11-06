//! The one place the chat meets the editor's MCP server (`editor_core::mcp`). `main.rs` calls
//! `wire` once the server runs; with no server, sessions start without the music tools and a
//! message sent during a turn waits in the chat and goes out as the next prompt.

use crate::acp::Kind;
use editor_core::mcp::{Inbox, McpServer, AGENT_HEADER};
use serde_json::{json, Value};
use std::sync::OnceLock;

/// The server name the agents see. Claude names the tools `mcp__music-editor__<tool>`.
pub const NAME: &str = "music-editor";
/// Codex's own per-tool-call limit is short; `render` through `run` can take minutes.
const CODEX_TOOL_TIMEOUT_SEC: u64 = 900;

struct Link {
    url: String,
    headers: Vec<(String, String)>,
    inbox: Inbox,
}

static LINK: OnceLock<Link> = OnceLock::new();

/// Called once at start-up with the running server.
pub fn wire(srv: &McpServer) {
    let _ = LINK.set(Link { url: srv.url(), headers: srv.headers(), inbox: srv.inbox() });
}

/// The server's headers plus the agent's name, so `commands.log` reads `agent:<name>`.
fn headers(kind: Kind) -> Option<(String, Vec<(String, String)>)> {
    let l = LINK.get()?;
    let mut h = l.headers.clone();
    h.push((AGENT_HEADER.into(), kind.id().into()));
    Some((l.url.clone(), h))
}

/// Hand a message typed during a turn to the server's inbox; its `run` tool gives it to the
/// agent after the next command batch. False when there is no server.
pub fn inbox_push(text: &str) -> bool {
    match LINK.get() {
        Some(l) => {
            l.inbox.push(text);
            true
        }
        None => false,
    }
}

/// Messages still in the inbox when a turn ends (the agent made no further `run` call). The chat
/// sends them as the next prompt.
pub fn inbox_take_unread() -> Vec<String> {
    LINK.get().map(|l| l.inbox.drain()).unwrap_or_default()
}

/// The `mcpServers` entry for `session/new` and `session/load`: HTTP, the token in an
/// Authorization header, never on a command line. Claude only: Codex gets the server through
/// `codex_config`, which can also set approval and the time limit.
pub fn session_servers(kind: Kind, agent_has_http: bool) -> Vec<Value> {
    match (kind, agent_has_http, headers(kind)) {
        (Kind::Claude, true, Some((url, h))) => vec![json!({
            "type": "http",
            "name": NAME,
            "url": url,
            "headers": h.iter().map(|(k, v)| json!({ "name": k, "value": v })).collect::<Vec<_>>(),
        })],
        _ => vec![],
    }
}

/// `_meta` for Claude's `session/new`: our own music tools run without asking each time. Every
/// other tool keeps the default permission mode.
pub fn session_meta(kind: Kind) -> Option<Value> {
    match (kind, LINK.get()) {
        (Kind::Claude, Some(_)) => Some(json!({ "claudeCode": { "options": { "allowedTools": [format!("mcp__{NAME}")] } } })),
        _ => None,
    }
}

/// `CODEX_CONFIG` for codex-acp (passed in the environment, not argv). codex-acp puts it in each
/// thread's config. It carries our server with `default_tools_approval_mode = "approve"` and a
/// longer `tool_timeout_sec`, which the ACP `mcpServers` entry can't express.
pub fn codex_config() -> Option<String> {
    let (url, h) = headers(Kind::Codex)?;
    Some(codex_config_for(&url, &h))
}

fn codex_config_for(url: &str, h: &[(String, String)]) -> String {
    let headers: serde_json::Map<String, Value> = h.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
    json!({ "mcp_servers": { NAME: {
        "url": url,
        "http_headers": headers,
        "default_tools_approval_mode": "approve",
        "tool_timeout_sec": CODEX_TOOL_TIMEOUT_SEC,
    } } })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::NewSessionRequest;

    /// The entry's shape is what the ACP schema reads as an HTTP server with headers.
    #[test]
    fn http_entry_parses_as_acp() {
        let entry = json!({
            "type": "http", "name": NAME, "url": "http://127.0.0.1:7391/mcp",
            "headers": [{ "name": "Authorization", "value": "Bearer abc" }, { "name": AGENT_HEADER, "value": "claude" }],
        });
        let req: NewSessionRequest =
            serde_json::from_value(json!({ "cwd": "C:\\x", "mcpServers": [entry], "_meta": session_meta_for_test() })).unwrap();
        let back = serde_json::to_value(&req).unwrap();
        assert_eq!(back["mcpServers"][0]["type"], "http");
        assert_eq!(back["mcpServers"][0]["headers"][1]["value"], "claude");
        assert_eq!(back["_meta"]["claudeCode"]["options"]["allowedTools"][0], "mcp__music-editor");
    }

    fn session_meta_for_test() -> Value {
        json!({ "claudeCode": { "options": { "allowedTools": [format!("mcp__{NAME}")] } } })
    }

    #[test]
    fn codex_config_has_approval_and_timeout() {
        let c: Value = serde_json::from_str(&codex_config_for("http://127.0.0.1:1/mcp", &[("Authorization".into(), "Bearer t".into())])).unwrap();
        let s = &c["mcp_servers"][NAME];
        assert_eq!(s["http_headers"]["Authorization"], "Bearer t");
        assert_eq!(s["default_tools_approval_mode"], "approve");
        assert_eq!(s["tool_timeout_sec"], 900);
    }
}
