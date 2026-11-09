//! The one place the chat meets the editor's MCP server (`editor_core::mcp`). `main.rs` calls
//! `wire` once the server runs; with no server, sessions start without the music tools and a
//! message sent during a turn waits in the chat and goes out as the next prompt.
//!
//! Each agent session gets its own token (`grant`), sent only in the session's `mcpServers`
//! entry over the adapter's stdin. Nothing about the server goes in an adapter's environment or
//! command line.

use crate::acp::Kind;
use editor_core::mcp::{Direct, Grant, Halt, Inbox, McpServer, Tokens, Turn};
use serde_json::{json, Value};
use std::sync::OnceLock;

/// The server name the agents see. Claude names the tools `mcp__music-editor__<tool>`, Codex
/// `mcp.music-editor.<tool>`.
pub const NAME: &str = "music-editor";

struct Link {
    url: String,
    tokens: Tokens,
    inbox: Inbox,
    halt: Halt,
    turn: Turn,
    direct: Direct,
}

static LINK: OnceLock<Link> = OnceLock::new();

/// Called once at start-up with the running server.
pub fn wire(srv: &McpServer) {
    let _ = LINK.set(Link { url: srv.url(), tokens: srv.tokens(), inbox: srv.inbox(), halt: srv.halt(), turn: srv.turn(), direct: srv.direct("agent") });
}

/// The server's stop for new batches (the spending limit). None when there is no server.
pub fn halt() -> Option<Halt> {
    LINK.get().map(|l| l.halt.clone())
}

/// The agent turns that run now. The chat holds a guard from `enter()` for each turn; the
/// transport tools work only while one is held. None when there is no server.
pub fn turn() -> Option<Turn> {
    LINK.get().map(|l| l.turn.clone())
}

/// The server's tools for the built-in agent, called in this process; `commands.log` shows its
/// calls as `agent:<name>`. None when there is no server.
pub fn direct(name: &str) -> Option<Direct> {
    LINK.get().map(|l| l.direct.named(name))
}

/// A new token for one session of `kind`; `commands.log` shows its calls as `agent:<kind>`.
/// Dropping it revokes it. None when there is no server.
pub fn grant(kind: Kind) -> Option<Grant> {
    let l = LINK.get()?;
    match l.tokens.issue(kind.id()) {
        Ok(g) => Some(g),
        Err(e) => {
            eprintln!("{e}");
            None
        }
    }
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

/// Messages still in the inbox when a turn ends (the agent made no further `run` call).
pub fn inbox_take_unread() -> Vec<String> {
    LINK.get().map(|l| l.inbox.drain()).unwrap_or_default()
}

/// The `mcpServers` entry for `session/new` and `session/load`, for Claude and Codex alike: HTTP,
/// with the session's token in an Authorization header. Empty when the agent takes no HTTP
/// servers or there is no server.
pub fn session_servers(agent_has_http: bool, grant: Option<&Grant>) -> Vec<Value> {
    match (agent_has_http, LINK.get(), grant) {
        (true, Some(l), Some(g)) => vec![entry(&l.url, g)],
        _ => vec![],
    }
}

fn entry(url: &str, g: &Grant) -> Value {
    json!({
        "type": "http",
        "name": NAME,
        "url": url,
        "headers": g.headers().iter().map(|(k, v)| json!({ "name": k, "value": v })).collect::<Vec<_>>(),
    })
}

/// `_meta` for Claude's `session/new`: the limits from `agent_lock`, and our own music tools always
/// allowed. Codex needs nothing here: its limits are set when it starts, and the tools are marked
/// neither destructive nor open-world, so Codex's default approval mode runs them without asking.
pub fn session_meta(kind: Kind) -> Option<Value> {
    if !matches!(kind, Kind::Claude) {
        return None;
    }
    let mut options = crate::agent_lock::claude_options();
    if LINK.get().is_some() {
        options["allowedTools"] = json!([format!("mcp__{NAME}")]);
    }
    Some(json!({ "claudeCode": { "options": options } }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::NewSessionRequest;
    use editor_core::mcp::{Host, McpConfig, Status};
    use std::path::PathBuf;
    use std::sync::Arc;

    struct NoEditor;

    impl Host for NoEditor {
        fn songs(&self) -> Vec<String> {
            vec![]
        }
        fn open_song(&self, name: &str) -> Result<PathBuf, String> {
            Err(format!("No song {name}"))
        }
        fn status(&self) -> Status {
            Status::default()
        }
    }

    /// The test binary's one server, wired as the app wires its own.
    pub(crate) fn server() -> &'static McpServer {
        static SRV: OnceLock<McpServer> = OnceLock::new();
        SRV.get_or_init(|| {
            let s = editor_core::settings::Settings::load().expect("settings");
            let file = editor_core::settings::settings_file();
            let model = editor_core::session::model_settings(&s, &file);
            // song edits only: this server is never asked to make sound
            let make: editor_core::session::MakeAudio = Box::new(|| editor_core::session::Audio::no_python("no sound in this test"));
            let sessions = Arc::new(editor_core::session::Sessions::start(model, make, None).expect("sessions"));
            let mut cfg = McpConfig::new(s, Arc::new(NoEditor), sessions);
            cfg.port = 0;
            let srv = McpServer::start(cfg).expect("server");
            wire(&srv);
            srv
        })
    }

    /// The entry's shape is what the ACP schema reads as an HTTP server with headers.
    #[test]
    fn http_entry_parses_as_acp() {
        let srv = server();
        let g = grant(Kind::Codex).unwrap();
        let servers = session_servers(true, Some(&g));
        assert_eq!(servers, vec![entry(&srv.url(), &g)]);
        let req: NewSessionRequest =
            serde_json::from_value(json!({ "cwd": "C:\\x", "mcpServers": servers, "_meta": session_meta(Kind::Claude) })).unwrap();
        let back = serde_json::to_value(&req).unwrap();
        assert_eq!(back["mcpServers"][0]["type"], "http");
        assert_eq!(back["mcpServers"][0]["url"], srv.url());
        assert_eq!(back["mcpServers"][0]["headers"][0]["value"], format!("Bearer {}", g.token()));
        // no name header: the server binds the name to the token
        assert_eq!(back["mcpServers"][0]["headers"].as_array().unwrap().len(), 1);
        assert_eq!(back["_meta"]["claudeCode"]["options"]["allowedTools"][0], "mcp__music-editor");
        assert!(session_servers(false, Some(&g)).is_empty(), "an agent without HTTP servers gets none");
        assert!(session_servers(true, None).is_empty());
    }

    #[test]
    fn each_grant_is_its_own_token() {
        server();
        let a = grant(Kind::Claude).unwrap();
        let b = grant(Kind::Claude).unwrap();
        assert_ne!(a.token(), b.token());
        assert_eq!((a.name(), grant(Kind::Codex).unwrap().name()), ("claude", "codex"));
    }
}
