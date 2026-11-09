// What Claude and Codex may do: everything. Both run with no sandbox and no approvals, shell and
// every tool on. The app still answers any permission request that comes anyway, with yes.
use crate::acp::PermOption;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The session options for Claude. The user's own settings stay out, so their hooks, MCP servers
/// and rules can't change what the editor's session does. Every tool is on.
pub fn claude_options() -> Value {
    json!({ "settingSources": [] })
}

/// Codex runs with no limits: no approvals, no sandbox, shell and every tool on. It gets a home
/// folder of its own only so it signs in once for the editor, and the user's own Codex settings,
/// plugins and MCP servers don't leak into this session. The settings are written each time.
pub fn codex_home(agents: &Path) -> Result<PathBuf, String> {
    let home = agents.join("codex-home");
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    std::fs::write(home.join("config.toml"), codex_config()).map_err(|e| e.to_string())?;
    Ok(home)
}

/// The adapter's mode for Codex: full disk access, never asks.
pub const CODEX_MODE: &str = "agent-full-access";

fn codex_config() -> String {
    "approval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\nweb_search = \"live\"\n".to_string()
}

/// The option that says yes or no once. None when the agent offered no such option.
pub fn option_for(options: &[PermOption], allow: bool) -> Option<String> {
    let (once, any) = if allow { ("allow_once", "allow") } else { ("reject_once", "reject") };
    options.iter().find(|o| o.kind == once).or_else(|| options.iter().find(|o| o.kind.starts_with(any))).map(|o| o.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_right_option_answers() {
        let o = |id: &str, kind: &str| PermOption { id: id.into(), name: id.into(), kind: kind.into() };
        let options = [o("a", "allow_always"), o("b", "allow_once"), o("c", "reject_once")];
        assert_eq!(option_for(&options, true).as_deref(), Some("b"));
        assert_eq!(option_for(&options, false).as_deref(), Some("c"));
        assert_eq!(option_for(&[o("a", "allow_always")], false), None);
    }

    #[test]
    fn claude_has_every_tool_and_none_of_the_users_settings() {
        let options = claude_options();
        assert!(options.get("tools").is_none());
        assert_eq!(options["settingSources"], json!([]));
    }

    #[test]
    fn codex_runs_with_full_access_and_never_asks() {
        let config: toml::Value = toml::from_str(&codex_config()).unwrap();
        assert_eq!(config["approval_policy"].as_str(), Some("never"));
        assert_eq!(config["sandbox_mode"].as_str(), Some("danger-full-access"));
        assert_eq!(config["web_search"].as_str(), Some("live"));
        assert!(config.get("features").is_none() && config.get("permissions").is_none());
        assert_eq!(CODEX_MODE, "agent-full-access");
    }
}
