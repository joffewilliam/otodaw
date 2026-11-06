//! The MCP tools and the server's instructions.

use super::inbox::wrote_while_you_worked;
use super::{status_text, Agent, Host, Inbox};
use crate::settings::Settings;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, JsonObject, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// The command guide, as built. The tool reads the code folder's copy first, so it stays
/// current while the tools change.
const GUIDE: &str = include_str!("../../../../docs/daw_commands.md");

pub(super) const INSTRUCTIONS: &str = "\
Tools for the music editor. You make the song open in the editor with short DAW commands, the \
way a producer works in a DAW. Call guide once before your first run: it lists every command.

- run takes command lines, the same text as `daw.py <song> -` in the guide. Use run, not daw.py \
in a shell.
- Start each turn with changes and picks.
- Treat the user's hand edits as direction, and carry them to similar places.
- Change a user edit only when you need to, and say why in done.
- Put a whole section in one run. A batch stops at the first failing line: fix that line and send \
the rest again.
- Work one section at a time: build it, render, measure, fix, then the next.
- When a sound is a matter of taste, offer 2 to 6 versions (offer, option, offer end).
- End each turn with done \"<summary>\".
- The user talks to you in the chat; skip the guide's notes commands. Messages the user sends \
while you work come after run's output.";

#[derive(Clone)]
pub(super) struct Tools {
    inner: Arc<Inner>,
}

struct Inner {
    host: Arc<dyn Host>,
    settings: Settings,
    settings_file: PathBuf,
    inbox: Inbox,
    list: Vec<Tool>,
}

fn schema(v: Value) -> Arc<JsonObject> {
    match v {
        Value::Object(m) => Arc::new(m),
        _ => unreachable!("tool schemas are objects"),
    }
}

fn no_args() -> Arc<JsonObject> {
    schema(json!({"type": "object", "properties": {}, "additionalProperties": false}))
}

fn read_only() -> ToolAnnotations {
    let mut a = ToolAnnotations::new();
    a.read_only_hint = Some(true);
    a.destructive_hint = Some(false);
    a.open_world_hint = Some(false);
    a
}

/// The song tools change only the open song, and every change can be undone (version history,
/// docs/editor.md part 7). Not destructive and not open-world: Codex's default approval mode
/// (`auto`) then runs them without asking, the same as `read_only` tools.
fn song_edit() -> ToolAnnotations {
    let mut a = ToolAnnotations::new();
    a.read_only_hint = Some(false);
    a.destructive_hint = Some(false);
    a.open_world_hint = Some(false);
    a
}

fn tool_list() -> Vec<Tool> {
    vec![
        Tool::new(
            "open_song",
            "Opens a song in the editor by name. Without a name, lists the songs.",
            schema(json!({
                "type": "object",
                "properties": {"name": {"type": "string", "description": "Song name, like riddim_01"}},
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "run",
            "Runs commands on the song open in the editor, one per line (# starts a comment): the same \
             text as `daw.py <song> -`. Stops at the first failing line. Returns the output.",
            schema(json!({
                "type": "object",
                "properties": {"commands": {"type": "string", "description": "Command lines, one per line"}},
                "required": ["commands"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new("changes", "What the user or another agent changed since your last changes.", no_args()).with_annotations(song_edit()),
        Tool::new("picks", "The user's picks from the sound options since your last picks, and the offers still open.", no_args())
            .with_annotations(song_edit()),
        Tool::new(
            "status",
            "The open song, the play position in bars, the loop and whether the render worker is busy.",
            no_args(),
        )
        .with_annotations(read_only()),
        Tool::new(
            "guide",
            "The full command guide: every command with examples, sample edits, patterns, offers and the producer rules.",
            no_args(),
        )
        .with_annotations(read_only()),
    ]
}

impl Tools {
    pub(super) fn new(host: Arc<dyn Host>, settings: Settings, settings_file: PathBuf, inbox: Inbox) -> Tools {
        Tools { inner: Arc::new(Inner { host, settings, settings_file, inbox, list: tool_list() }) }
    }
}

fn text(s: impl Into<String>) -> Result<CallToolResponse, ErrorData> {
    Ok(CallToolResult::success(vec![ContentBlock::text(s.into())]).into())
}

fn fail(s: impl Into<String>) -> Result<CallToolResponse, ErrorData> {
    Ok(CallToolResult::error(vec![ContentBlock::text(s.into())]).into())
}

/// The agent's name for `--who agent:<name>`: the name the request's token was issued for.
/// Nothing the client sends changes it.
fn agent_name(ctx: &RequestContext<RoleServer>) -> String {
    ctx.extensions
        .get::<http::request::Parts>()
        .and_then(|p| p.extensions.get::<Agent>())
        .map(|a| a.0.clone())
        .unwrap_or_else(|| "agent".into())
}

impl Inner {
    fn daw_py(&self) -> PathBuf {
        self.settings.code.join("tools").join("music").join("daw").join("daw.py")
    }

    fn open_song_path(&self) -> Result<PathBuf, String> {
        self.host.status().song_path.ok_or_else(|| "No song is open. Call open_song with a song name first.".to_string())
    }

    /// Run `daw.py --who <who> <song> <args>` with `stdin` as its input. Returns the output and
    /// whether it exited with 0. Stops the run when the call is cancelled.
    async fn daw(&self, who: &str, song: &Path, args: &[&str], stdin: Option<&str>, ctx: &RequestContext<RoleServer>) -> Result<(String, bool), String> {
        let python = self.settings.python();
        if !python.exists() {
            return Err(format!("No Python at {}. Run setup.py.", python.display()));
        }
        let mut cmd = tokio::process::Command::new(&python);
        cmd.arg("-I").arg(self.daw_py()).arg("--who").arg(who).arg(song).args(args);
        cmd.current_dir(&self.settings.code)
            .env("MUSIC_SETTINGS", &self.settings_file)
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().map_err(|e| format!("Starting daw.py: {e}"))?;
        if let Some(input) = stdin {
            let mut w = child.stdin.take().expect("stdin is piped");
            let input = input.to_string();
            tokio::spawn(async move {
                let _ = w.write_all(input.as_bytes()).await;
                let _ = w.shutdown().await;
            });
        }
        let out = tokio::select! {
            r = child.wait_with_output() => r.map_err(|e| format!("daw.py: {e}"))?,
            _ = ctx.ct.cancelled() => return Err("Stopped.".into()),
        };
        // Python on Windows writes \r\n
        let mut text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n").trim_end().to_string();
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n").trim_end().to_string();
        let code = out.status.code();
        if !matches!(code, Some(0) | Some(1)) {
            // not a failing command but a crash: show what Python said
            if !err.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            return Err(format!("daw.py stopped (exit {}):\n{text}", code.map(|c| c.to_string()).unwrap_or("none".into())));
        }
        Ok((text, code == Some(0)))
    }

    async fn call(&self, name: &str, args: &JsonObject, ctx: &RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let who = format!("agent:{}", agent_name(ctx));
        match name {
            "open_song" => {
                let Some(song) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    let open = self.host.status().song_name;
                    let names = self.host.songs();
                    if names.is_empty() {
                        return text("No songs in the song folders.");
                    }
                    let lines: Vec<String> = names.iter().map(|n| if *n == open { format!("{n} (open)") } else { n.clone() }).collect();
                    return text(lines.join("\n"));
                };
                let song = song.to_string();
                let host = self.host.clone();
                let opened = tokio::task::spawn_blocking(move || host.open_song(&song).map(|p| (song, p)))
                    .await
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
                let (song, path) = match opened {
                    Ok(x) => x,
                    Err(e) => return fail(e),
                };
                // The editor opens on its own thread: wait until it shows the song, so the next
                // run goes to it.
                for _ in 0..200 {
                    let st = self.host.status();
                    if st.song_path.as_deref() == Some(path.as_path()) {
                        return text(format!("Opened {song}.\n{}", status_text(&st)));
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                let e = self.host.status().error;
                fail(format!("The editor did not open {song} in 10 seconds{}", if e.is_empty() { ".".into() } else { format!(": {e}") }))
            }
            "run" => {
                // A tool error, not a protocol error: the agent reads it and calls again.
                let Some(commands) = args.get("commands").and_then(Value::as_str) else {
                    let got: Vec<&str> = args.keys().map(String::as_str).collect();
                    let got = if got.is_empty() { "no arguments".to_string() } else { format!("got {}", got.join(", ")) };
                    return fail(format!("run takes one argument, commands: the command lines, one per line ({got})"));
                };
                let song = match self.open_song_path() {
                    Ok(p) => p,
                    Err(e) => return fail(e),
                };
                let result = self.daw(&who, &song, &["-"], Some(commands), ctx).await;
                let mut out = match &result {
                    Ok((t, _)) => t.clone(),
                    Err(e) => e.clone(),
                };
                if let Some(m) = wrote_while_you_worked(&self.inbox.drain()) {
                    out.push_str("\n\n");
                    out.push_str(&m);
                }
                match result {
                    Ok((_, true)) => text(out),
                    _ => fail(out),
                }
            }
            "changes" | "picks" => {
                let song = match self.open_song_path() {
                    Ok(p) => p,
                    Err(e) => return fail(e),
                };
                match self.daw(&who, &song, &[name], None, ctx).await {
                    Ok((t, true)) => text(t),
                    Ok((t, false)) => fail(t),
                    Err(e) => fail(e),
                }
            }
            "status" => text(status_text(&self.host.status())),
            "guide" => {
                let f = self.settings.code.join("docs").join("daw_commands.md");
                text(std::fs::read_to_string(f).unwrap_or_else(|_| GUIDE.to_string()))
            }
            _ => Err(ErrorData::invalid_params(format!("no tool {name}"), None)),
        }
    }
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("music-editor", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.inner.list.clone()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.inner.list.iter().find(|t| t.name == name).cloned()
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.clone().unwrap_or_default();
        self.inner.call(&request.name, &args, &context).await
    }
}
