//! The one place the chat meets the editor's MCP server (branch feat/mcp-server). Wire these
//! three functions to that server at merge; nothing else in the chat knows about it.
//!
//! Until then there is no server: sessions start without the music tools, and a message sent
//! during a turn waits in the chat and goes out as the next prompt when the turn ends.

/// The running MCP server: its URL (`http://127.0.0.1:<port>/mcp`, port from settings, default
/// 7391) and this run's bearer token.
pub struct McpLink {
    pub url: String,
    pub token: String,
}

/// The server, when it runs. Merge: return the server's URL and its per-run token getter.
pub fn link() -> Option<McpLink> {
    None
}

/// Hand a message typed during a turn to the server's `Inbox`, which its `run` tool drains at the
/// agent's next command batch. False when there is no server. Merge: `inbox.push(text)`; true.
pub fn inbox_push(_text: &str) -> bool {
    false
}

/// Messages still in the `Inbox` when a turn ends: the agent made no further `run` call, so it
/// never read them. The chat sends them as the next prompt. Merge: drain the inbox here.
pub fn inbox_take_unread() -> Vec<String> {
    vec![]
}

/// The `mcpServers` entry for `session/new` and `session/load`: HTTP, with the token in an
/// Authorization header (never on a command line). Only for agents that advertise HTTP MCP.
pub fn session_servers(agent_has_http: bool) -> Vec<serde_json::Value> {
    match (agent_has_http, link()) {
        (true, Some(l)) => vec![serde_json::json!({
            "type": "http",
            "name": "music-editor",
            "url": l.url,
            "headers": [{ "name": "Authorization", "value": format!("Bearer {}", l.token) }],
        })],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use agent_client_protocol::v1::schema::NewSessionRequest;

    /// The entry's shape is what the ACP schema reads as an HTTP server with a header.
    #[test]
    fn http_entry_parses_as_acp() {
        let entry = serde_json::json!({
            "type": "http", "name": "music-editor", "url": "http://127.0.0.1:7391/mcp",
            "headers": [{ "name": "Authorization", "value": "Bearer abc" }],
        });
        let req: NewSessionRequest =
            serde_json::from_value(serde_json::json!({ "cwd": "C:\\x", "mcpServers": [entry] })).unwrap();
        let back = serde_json::to_value(&req).unwrap();
        assert_eq!(back["mcpServers"][0]["type"], "http");
        assert_eq!(back["mcpServers"][0]["headers"][0]["value"], "Bearer abc");
    }
}
