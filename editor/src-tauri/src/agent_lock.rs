// What Claude and Codex may do. They can read, search the web and use the editor's music tools,
// and they can change files only inside the projects, song and sample folders. There's no shell,
// because a shell can change anything. Neither asks the user: the app answers every permission
// request itself.
use crate::acp::PermOption;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

/// Claude's built-in tools. Anything else, the shell first of all, is not there at all.
const CLAUDE_TOOLS: [&str; 8] = ["Read", "Write", "Edit", "Glob", "Grep", "TodoWrite", "WebSearch", "WebFetch"];

/// Codex features that run commands or reach outside the editor.
const CODEX_OFF: [&str; 14] = [
    "shell_tool", "apps", "plugins", "browser_use", "browser_use_external", "in_app_browser", "computer_use",
    "multi_agent", "multi_agent_v2", "memories", "image_generation", "unified_exec", "guardian_approval", "tool_suggest",
];

/// Names in a path that hold sign-ins, keys or the agents' own settings. Never read or changed,
/// so a web page can't talk an agent into sending them anywhere or loosening this lock.
const PRIVATE: [&str; 8] = [".claude", ".claude.json", ".codex", ".agents", ".mcp.json", ".ssh", ".aws", ".gnupg"];

/// The session options for Claude. Without the user's own settings, an allow rule or an MCP
/// server in them can't get around the lock.
pub fn claude_options() -> Value {
    json!({ "tools": CLAUDE_TOOLS, "settingSources": [] })
}

/// Codex gets a home folder of its own, so the user's own Codex settings, plugins, MCP servers
/// and running Codex app can't reach this session. It signs in once for the editor. Its settings
/// are written each time. Codex reads files through its shell, so it has no way to read loose
/// files; it works through the music tools, the web and file patches.
pub fn codex_home(agents: &Path) -> Result<PathBuf, String> {
    let home = agents.join("codex-home");
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    std::fs::write(home.join("config.toml"), codex_config()).map_err(|e| e.to_string())?;
    Ok(home)
}

fn codex_config() -> String {
    let mut t = String::from("approval_policy = \"on-request\"\napprovals_reviewer = \"user\"\nweb_search = \"live\"\n\n[features]\n");
    for f in CODEX_OFF {
        t.push_str(&format!("{f} = false\n"));
    }
    t
}

/// The folders an agent may change: the settings' projects, song and sample folders and the
/// installed libraries. Read each time, so a sample folder added in Settings counts at once.
pub fn roots() -> Vec<PathBuf> {
    let Ok(s) = editor_core::settings::Settings::load() else { return vec![] };
    let mut v = vec![s.projects.clone(), s.tools.join("libs")];
    v.extend(s.song_folders.iter().cloned());
    v.extend(s.sample_folders.iter().cloned());
    v
}

/// `path` with `.` and `..` worked out and junctions and links followed as far as it exists, in
/// lower case for comparing. None when `..` climbs past the top.
fn resolved(path: &Path) -> Option<PathBuf> {
    let mut plain = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !plain.pop() {
                    return None;
                }
            }
            other => plain.push(other.as_os_str()),
        }
    }
    let mut existing = plain.as_path();
    let mut rest = vec![];
    let real = loop {
        if let Ok(r) = existing.canonicalize() {
            break r;
        }
        rest.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?;
    };
    let full = rest.into_iter().rev().fold(real, |p, part| p.join(part));
    Some(PathBuf::from(full.to_string_lossy().to_lowercase()))
}

pub fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(p) = resolved(path) else { return false };
    roots.iter().filter_map(|r| resolved(r)).any(|r| p.starts_with(r))
}

fn private(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| PRIVATE.contains(&part.to_lowercase().as_str()))
}

/// Every path a tool call names, in the fields Claude's and Codex's adapters fill.
fn paths_of(call: &Value) -> Vec<String> {
    let raw = &call["rawInput"];
    let mut v: Vec<String> = ["file_path", "notebook_path", "path"].iter().filter_map(|k| raw[*k].as_str().map(String::from)).collect();
    if let Some(changes) = raw["changes"].as_object() {
        v.extend(changes.keys().cloned());
    }
    for list in ["locations", "content"] {
        v.extend(call[list].as_array().into_iter().flatten().filter_map(|x| x["path"].as_str().map(String::from)));
    }
    v
}

/// May this `session/request_permission` request go ahead? The editor's own tools, reading,
/// searching and web lookups, and changes to files inside `roots`. `cwd` is what a relative path
/// starts from.
pub fn allowed(request: &Value, cwd: &Path, roots: &[PathBuf]) -> bool {
    let call = &request["toolCall"];
    let name = call["_meta"]["claudeCode"]["toolName"].as_str().unwrap_or_default();
    if name.starts_with(&format!("mcp__{}__", crate::acp_mcp::NAME)) {
        return true;
    }
    let paths = paths_of(call);
    let pattern = if name == "Glob" { call["rawInput"]["pattern"].as_str().unwrap_or_default() } else { "" };
    if private(pattern) || paths.iter().any(|p| private(p)) {
        return false;
    }
    match call["kind"].as_str().unwrap_or_default() {
        "read" | "search" | "fetch" => true,
        "edit" => !paths.is_empty() && paths.iter().all(|p| inside(&cwd.join(p), roots)),
        _ => false,
    }
}

/// The option that says yes or no once. None when the agent offered no such option.
pub fn option_for(options: &[PermOption], allow: bool) -> Option<String> {
    let (once, any) = if allow { ("allow_once", "allow") } else { ("reject_once", "reject") };
    options.iter().find(|o| o.kind == once).or_else(|| options.iter().find(|o| o.kind.starts_with(any))).map(|o| o.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("agent_lock_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("songs/a")).unwrap();
        std::fs::create_dir_all(d.join("private")).unwrap();
        d
    }

    fn call(kind: &str, tool: &str, input: Value) -> Value {
        json!({ "toolCall": { "kind": kind, "rawInput": input, "_meta": { "claudeCode": { "toolName": tool } } } })
    }

    #[test]
    fn changes_stay_inside_the_folders() {
        let d = scratch("files");
        let (root, cwd) = (vec![d.join("songs")], d.join("songs/a"));
        let at = |p: PathBuf| json!({ "file_path": p.display().to_string() });
        assert!(allowed(&call("edit", "Write", at(d.join("songs/a/new/take.txt"))), &cwd, &root));
        assert!(allowed(&call("edit", "Edit", json!({ "file_path": "take.txt" })), &cwd, &root));
        assert!(!allowed(&call("edit", "Write", at(d.join("private/key.txt"))), &cwd, &root));
        assert!(!allowed(&call("edit", "Edit", json!({ "file_path": "../../private/key.txt" })), &cwd, &root));
        assert!(!allowed(&call("edit", "Write", json!({})), &cwd, &root));
    }

    #[test]
    fn reading_and_the_web_are_open_but_sign_ins_are_not() {
        let d = scratch("read");
        let (root, cwd) = (vec![d.join("songs")], d.join("songs/a"));
        let at = |p: PathBuf| json!({ "file_path": p.display().to_string() });
        assert!(allowed(&call("read", "Read", at(d.join("private/notes.txt"))), &cwd, &root));
        assert!(allowed(&call("search", "Grep", json!({ "pattern": "x", "path": d.join("private").display().to_string() })), &cwd, &root));
        assert!(allowed(&call("search", "Glob", json!({ "pattern": "**/*.wav" })), &cwd, &root));
        assert!(allowed(&call("fetch", "WebFetch", json!({ "url": "https://example.com" })), &cwd, &root));
        assert!(!allowed(&call("read", "Read", json!({ "file_path": "C:/Users/x/.claude/.credentials.json" })), &cwd, &root));
        assert!(!allowed(&call("read", "Read", json!({ "file_path": "C:\\Users\\x\\.SSH\\id_rsa" })), &cwd, &root));
        assert!(!allowed(&call("search", "Glob", json!({ "pattern": "C:/Users/x/.codex/*" })), &cwd, &root));
        assert!(!allowed(&call("edit", "Write", json!({ "file_path": ".codex/config.toml" })), &cwd, &root));
    }

    #[test]
    fn a_folder_that_starts_the_same_is_not_inside() {
        let d = scratch("prefix");
        std::fs::create_dir_all(d.join("songs2")).unwrap();
        assert!(!inside(&d.join("songs2/x.txt"), &[d.join("songs")]));
        assert!(inside(&PathBuf::from(d.join("SONGS/a/x.txt").display().to_string()), &[d.join("songs")]));
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_out_of_the_folder_is_outside() {
        let d = scratch("junction");
        let link = d.join("songs").join("out");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(d.join("private")).output().unwrap();
        assert!(made.status.success());
        assert!(!inside(&link.join("key.txt"), &[d.join("songs")]));
        std::fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn shells_and_unknown_tools_are_refused_and_the_music_tools_are_not() {
        let d = scratch("kinds");
        let root = vec![d.join("songs")];
        let name = crate::acp_mcp::NAME;
        let evil = format!("mcp__{name}-evil__run");
        for (kind, tool) in [("execute", "Bash"), ("other", "mcp__someone_else__x"), ("other", evil.as_str()), ("", "")] {
            assert!(!allowed(&call(kind, tool, json!({ "file_path": d.join("songs/a/x").display().to_string() })), &d, &root), "{tool}");
        }
        assert!(allowed(&call("other", &format!("mcp__{name}__run"), json!({})), &d, &root));
    }

    #[test]
    fn codex_file_changes_name_their_paths_in_either_field() {
        let d = scratch("codex");
        let (root, cwd) = (vec![d.join("songs")], d.join("songs/a"));
        let inn = d.join("songs/a/x.txt").display().to_string();
        let out = d.join("private/x.txt").display().to_string();
        let located = |p: &str| json!({ "toolCall": { "kind": "edit", "locations": [{ "path": p }] } });
        let diffed = |p: &str| json!({ "toolCall": { "kind": "edit", "content": [{ "type": "diff", "path": p }] } });
        assert!(allowed(&located(&inn), &cwd, &root));
        assert!(!allowed(&located(&out), &cwd, &root));
        assert!(!allowed(&diffed(&out), &cwd, &root));
        let both = json!({ "toolCall": { "kind": "edit", "locations": [{ "path": inn }, { "path": out }] } });
        assert!(!allowed(&both, &cwd, &root));
    }

    #[test]
    fn the_right_option_answers() {
        let o = |id: &str, kind: &str| PermOption { id: id.into(), name: id.into(), kind: kind.into() };
        let options = [o("a", "allow_always"), o("b", "allow_once"), o("c", "reject_once")];
        assert_eq!(option_for(&options, true).as_deref(), Some("b"));
        assert_eq!(option_for(&options, false).as_deref(), Some("c"));
        assert_eq!(option_for(&[o("a", "allow_always")], false), None);
    }

    #[test]
    fn neither_agent_has_a_shell_and_both_have_the_web() {
        let tools = claude_options()["tools"].clone();
        let has = |n: &str| tools.as_array().unwrap().iter().any(|t| t == n);
        assert!(!has("Bash") && !has("PowerShell"));
        assert!(has("WebSearch") && has("WebFetch"));
        let config: toml::Value = toml::from_str(&codex_config()).unwrap();
        assert_eq!(config["features"]["shell_tool"].as_bool(), Some(false));
        assert_eq!(config["features"]["computer_use"].as_bool(), Some(false));
        assert_eq!(config["approval_policy"].as_str(), Some("on-request"));
        assert_eq!(config["web_search"].as_str(), Some("live"));
    }
}
