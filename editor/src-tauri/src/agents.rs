// The agent setup screen (docs/app_shell.md, part 7): what is installed for each agent, installing
// and updating its adapter with npm, and the API key in Windows Credential Manager.
//
// The page is editor/src/settings/agents.ts. Signing in is the agent's own login in the in-app
// terminal (acp_chat.rs); this file never sees a code or a token. A key goes from the page to
// Credential Manager and from there into the agent's environment when it starts (`key_env`). It is
// never logged and never sent back to the page.

use crate::acp::{self, Kind};
use crate::App;
use editor_core::builtin::{self, Provider};
use editor_core::credentials::Store;
use editor_core::settings::{Auth, Settings};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tauri::{AppHandle, Emitter, Manager, State};

/// The adapter versions the app is built and tested with. Install and Update stay inside these
/// ranges: a new major version of an adapter can change how the app talks to it, so that is a new
/// release of the app, not a button.
pub fn range(kind: Kind) -> &'static str {
    match kind {
        Kind::Claude => "^0.101.0",
        Kind::Codex => "^2.5.0",
    }
}

/// The adapters need this Node.js major version or a later one.
pub const NODE_MAJOR: u64 = 22;

fn kind_of(s: &str) -> Result<Kind, String> {
    Kind::parse(s).ok_or_else(|| "No such agent.".to_string())
}

fn load(app: &App) -> Result<Settings, String> {
    app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())
}

// ------------------------------------------------------------------ versions

/// `1.2.3` (or `v1.2.3`, or `1.2.3-beta.1`) as numbers. A version with a pre-release part is
/// `None`: the app never offers one.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    if s.contains('-') {
        return None;
    }
    let mut it = s.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next()?.parse().ok()?;
    let c = it.next()?.parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((a, b, c))
}

/// The newest version in what `npm view <package>@<range> version --json` printed: one string
/// when a single version matches, a list when several do.
pub fn newest_in(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let all: Vec<String> = match v {
        Value::String(s) => vec![s],
        Value::Array(a) => a.into_iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    };
    all.into_iter().filter_map(|s| parse_version(&s).map(|p| (p, s))).max_by_key(|(p, _)| *p).map(|(_, s)| s)
}

/// Is `latest` newer than `installed`?
pub fn is_newer(latest: &str, installed: &str) -> bool {
    match (parse_version(latest), parse_version(installed)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// `v22.1.0` -> 22.
fn node_major(text: &str) -> Option<u64> {
    text.trim().trim_start_matches('v').split('.').next()?.parse().ok()
}

/// The first version-like word of `--version` output (`2.1.3 (Claude Code)` -> `2.1.3`).
fn first_version(text: &str) -> Option<String> {
    text.split_whitespace().map(|w| w.trim_start_matches('v')).find(|w| parse_version(w).is_some()).map(String::from)
}

// ------------------------------------------------------------------ what is installed

/// The version in `<agents>\<kind>\node_modules\<package>\package.json`.
pub fn installed_version(kind: Kind, agents: &Path) -> Option<String> {
    let f = agents.join(kind.id()).join("node_modules").join(kind.package()).join("package.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()?;
    v["version"].as_str().map(String::from)
}

/// `npm` as a program. `MUSIC_EDITOR_NPM` replaces it (tests).
pub fn npm_program() -> Option<PathBuf> {
    std::env::var_os("MUSIC_EDITOR_NPM").filter(|s| !s.is_empty()).map(PathBuf::from).or_else(|| acp::on_path("npm"))
}

/// The facts the screen draws, without the network: Node.js, the vendor's CLI, the adapter, the
/// sign-in, and the key.
#[tauri::command]
pub async fn agent_check(app: State<'_, App>, kind: String) -> Result<Value, String> {
    let k = kind_of(&kind)?;
    let s = load(&app)?;
    tauri::async_runtime::spawn_blocking(move || check(k, &s)).await.map_err(|e| e.to_string())
}

pub fn check(k: Kind, s: &Settings) -> Value {
    let agents = s.agents_folder();
    let node = acp::on_path("node");
    let node_version = node.as_ref().and_then(|n| acp::run_quiet(n, &["--version"], &[], 10).ok()).filter(|(c, _)| *c == 0).map(|(_, t)| t.trim().to_string());
    let node_ok = node_version.as_deref().and_then(node_major).is_some_and(|m| m >= NODE_MAJOR);
    let cli = acp::find_cli(k);
    let cli_version = cli.as_ref().and_then(|c| acp::run_quiet(c, &["--version"], &[], 20).ok()).filter(|(c, _)| *c == 0).and_then(|(_, t)| first_version(&t));
    let adapter = installed_version(k, &agents);
    let mode = s.agent.auth(k.id());
    let has_key = Store::app().has(k.id()).unwrap_or(false);
    // the vendor's own status command is the one source for "signed in"; with a key there is no
    // sign-in
    let signed_in = match (&cli, mode) {
        (_, Auth::Key) => Some(has_key),
        (Some(_), Auth::Subscription) => match acp::find(k, &agents) {
            Ok(l) => acp::signed_in(&l).ok(),
            Err(_) => cli.as_ref().and_then(|c| signed_in_cli(k, c)),
        },
        (None, _) => None,
    };
    json!({
        "kind": k.id(),
        "name": k.name(),
        "node": { "version": node_version, "ok": node_ok, "need": NODE_MAJOR },
        "npm": npm_program().is_some(),
        "cli": { "path": cli.as_ref().map(|p| editor_core::settings::posix(p)), "version": cli_version },
        "adapter": { "package": k.package(), "version": adapter, "range": range(k), "folder": editor_core::settings::posix(&agents.join(k.id())) },
        "auth": mode.id(),
        "has_key": has_key,
        "model": s.agent.model(k.id()),
        "effort": s.agent.effort(k.id()),
        "daily_limit": s.agent.daily_limit,
        "spent_today": editor_core::spend::Ledger::app().spent(k.id(), &editor_core::spend::today()),
        "signed_in": signed_in,
    })
}

/// **Sign out**: the vendor CLI's own sign-out. The screen then starts the agent again, so the
/// chat shows **Sign in**.
#[tauri::command]
pub async fn agent_signout(kind: String) -> Result<(), String> {
    let k = kind_of(&kind)?;
    let cli = acp::find_cli(k).ok_or_else(|| format!("{} is not installed.", k.name()))?;
    tauri::async_runtime::spawn_blocking(move || acp::sign_out(k, &cli)).await.map_err(|e| e.to_string())?
}

/// The same status command `acp::signed_in` runs, for when no adapter is installed yet.
fn signed_in_cli(k: Kind, cli: &Path) -> Option<bool> {
    let args: &[&str] = match k {
        Kind::Claude => &["auth", "status"],
        Kind::Codex => &["login", "status"],
    };
    let (code, text) = acp::run_quiet(cli, args, &[], 20).ok()?;
    Some(match k {
        Kind::Claude => code == 0 && serde_json::from_str::<Value>(&text).ok().and_then(|v| v["loggedIn"].as_bool()).unwrap_or(code == 0),
        Kind::Codex => code == 0,
    })
}

/// The newest adapter version inside the app's range, from the npm registry. Separate from
/// `agent_check` because it needs the network.
#[tauri::command]
pub async fn agent_latest(app: State<'_, App>, kind: String) -> Result<Value, String> {
    let k = kind_of(&kind)?;
    let s = load(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let installed = installed_version(k, &s.agents_folder());
        match latest(k) {
            Ok(v) => json!({ "latest": v, "update": installed.as_deref().is_some_and(|i| is_newer(&v, i)), "error": Value::Null }),
            Err(e) => json!({ "latest": Value::Null, "update": false, "error": e }),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

fn latest(k: Kind) -> Result<String, String> {
    let npm = npm_program().ok_or("npm is not installed.")?;
    let spec = format!("{}@{}", k.package(), range(k));
    let (code, text) = acp::run_quiet(&npm, &["view", &spec, "version", "--json"], &[], 40)?;
    if code != 0 {
        return Err(npm_error(&text));
    }
    newest_in(&text).ok_or_else(|| "npm didn't give a version.".to_string())
}

// ------------------------------------------------------------------ install and update

/// The lines npm printed, cut down to one plain line for the screen.
pub fn npm_error(text: &str) -> String {
    let lower = text.to_lowercase();
    let hit = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if hit(&["enotfound", "etimedout", "eai_again", "econnrefused", "econnreset", "network"]) {
        return "Can't reach the npm registry. Check the internet connection.".into();
    }
    if hit(&["eacces", "eperm"]) {
        return "Can't write to the agents folder.".into();
    }
    if hit(&["enospc"]) {
        return "The disk is full.".into();
    }
    if hit(&["etarget", "notarget", "e404", "404 not found"]) {
        return "npm has no such version.".into();
    }
    let last = text
        .lines()
        .map(|l| l.trim().trim_start_matches("npm error").trim_start_matches("npm ERR!").trim())
        .rfind(|l| !l.is_empty() && !l.starts_with("A complete log"));
    last.map(String::from).unwrap_or_else(|| "npm failed.".into())
}

/// The arguments of `npm install` for an adapter. `--ignore-scripts` keeps install scripts from
/// running; `--omit=optional` skips the copy of the vendor's CLI the packages bundle, so the
/// adapter runs the user's own.
pub fn install_args(k: Kind, dry_run: bool) -> Vec<String> {
    let mut a: Vec<String> = ["install", "--ignore-scripts", "--omit=optional", "--no-audit", "--no-fund", "--loglevel=http"].iter().map(|s| s.to_string()).collect();
    if dry_run {
        a.push("--dry-run".into());
    }
    a.push(format!("{}@{}", k.package(), range(k)));
    a
}

/// Run `npm install` for `k` in `<agents>\<kind>`, calling `line` with each line npm prints.
pub fn install_blocking(npm: &Path, agents: &Path, k: Kind, dry_run: bool, line: &mut dyn FnMut(&str)) -> Result<(), String> {
    let dir = agents.join(k.id());
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let pkg = dir.join("package.json");
    if !pkg.exists() {
        std::fs::write(&pkg, format!("{{\"name\":\"{}-agent\",\"private\":true}}", k.id())).map_err(|e| format!("{}: {e}", pkg.display()))?;
    }
    let mut cmd = std::process::Command::new(npm);
    cmd.args(install_args(k, dry_run)).current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(acp::CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", npm.display()))?;
    let job = acp::Job::new();
    job.add(child.id());
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = tx.send(l);
        }
    });
    std::thread::spawn(move || {
        for l in BufReader::new(err).lines().map_while(Result::ok) {
            let _ = tx2.send(l);
        }
    });
    let mut all = String::new();
    // ends when both pipes close
    for l in rx {
        if !l.trim().is_empty() {
            line(l.trim());
        }
        if all.len() < 20_000 {
            all.push_str(&l);
            all.push('\n');
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(npm_error(&all))
    }
}

/// **Install** or **Update**: npm in the background. Lines arrive as `agent-install` events with
/// the agent's id; the last has `done`. `dry_run` runs `npm install --dry-run`: the same steps
/// without changing the folder.
#[tauri::command]
pub fn agent_install(handle: AppHandle, kind: String, dry_run: Option<bool>) -> Result<(), String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    let k = kind_of(&kind)?;
    let app = handle.state::<App>();
    let agents = load(&app)?.agents_folder();
    if acp::on_path("node").is_none() {
        return Err(acp::Missing::Node.line(k));
    }
    let npm = npm_program().ok_or("npm is not installed.")?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("An install is running.".into());
    }
    let dry = dry_run.unwrap_or(false);
    std::thread::spawn(move || {
        let id = k.id();
        let r = install_blocking(&npm, &agents, k, dry, &mut |l| {
            let _ = handle.emit("agent-install", json!({ "kind": id, "line": l }));
        });
        RUNNING.store(false, Ordering::SeqCst);
        let _ = handle.emit("agent-install", json!({ "kind": id, "done": true, "ok": r.is_ok(), "error": r.err().unwrap_or_default(), "dry": dry }));
    });
    Ok(())
}

// ------------------------------------------------------------------ the API key

/// The environment variables that carry a key to the agent's process.
pub fn key_vars(k: Kind) -> &'static [&'static str] {
    match k {
        Kind::Claude => &["ANTHROPIC_API_KEY"],
        Kind::Codex => &["CODEX_API_KEY", "OPENAI_API_KEY"],
    }
}

/// The key as environment for the agent's process, when the agent is set to use a key. Read from
/// Credential Manager here, at the start, and handed to the process; kept nowhere else.
pub fn key_env(k: Kind, mode: Auth, store: &Store) -> Result<Vec<(String, String)>, String> {
    if mode != Auth::Key {
        return Ok(vec![]);
    }
    let key = store.get(k.id())?.filter(|s| !s.trim().is_empty()).ok_or_else(|| "Add an API key.".to_string())?;
    Ok(key_vars(k).iter().map(|v| (v.to_string(), key.clone())).collect())
}

/// Save the key of an agent in Credential Manager.
pub fn set_key(store: &Store, k: Kind, key: &str) -> Result<(), String> {
    set_key_named(store, k.id(), key)
}

/// The credential name of an agent that takes a key: `claude`, `codex` or `openrouter`.
pub fn key_name(agent: &str) -> Result<&'static str, String> {
    if let Some(k) = Kind::parse(agent) {
        return Ok(k.id());
    }
    match Provider::parse(agent) {
        Some(p) if p.needs_key() => Ok(p.id()),
        _ => Err("No such agent.".into()),
    }
}

/// Save a key under its credential name.
pub fn set_key_named(store: &Store, name: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Paste the API key.".into());
    }
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("A key has no spaces or line breaks.".into());
    }
    store.set(name, key)
}

/// Store the key. Nothing is sent anywhere here.
#[tauri::command]
pub fn agent_key_set(kind: String, key: String) -> Result<(), String> {
    set_key_named(&Store::app(), key_name(&kind)?, &key)
}

#[tauri::command]
pub fn agent_key_clear(kind: String) -> Result<(), String> {
    Store::app().delete(key_name(&kind)?)
}

// ------------------------------------------------------------------ the built-in agent

/// The built-in agent's setup facts: the key (OpenRouter), the model, and the check's one line.
/// A local server lists its models here (`/v1/models`); OpenRouter checks the key (`/key`).
#[tauri::command]
pub async fn builtin_check(app: State<'_, App>, kind: String) -> Result<Value, String> {
    let p = Provider::parse(&kind).ok_or("No such agent.")?;
    let s = load(&app)?;
    let key = if p.needs_key() { Store::app().get(p.id()).ok().flatten().filter(|k| !k.trim().is_empty()) } else { None };
    let has_key = key.is_some();
    let model = s.agent.model(p.id());
    let cfg = builtin::Config::new(p, model.as_deref().unwrap_or(""), key);
    let ch = builtin::check(&cfg).await;
    Ok(facts_json(p, has_key, model, &ch, s.agent.daily_limit, editor_core::spend::Ledger::app().spent(p.id(), &editor_core::spend::today())))
}

/// What the page draws for a built-in provider (src/settings/model.ts `BuiltinFacts`).
pub fn facts_json(p: Provider, has_key: bool, model: Option<String>, ch: &builtin::Check, limit: Option<f64>, spent: f64) -> Value {
    json!({
        "kind": p.id(),
        "name": p.name(),
        "builtin": true,
        "needs_key": p.needs_key(),
        "has_key": has_key,
        "model": model,
        "models": ch.models,
        "ok": ch.ok,
        "line": ch.line,
        "daily_limit": if p.needs_key() { limit } else { None },
        "spent_today": spent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("agents-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn versions_parse_and_compare() {
        assert_eq!(parse_version("0.101.3"), Some((0, 101, 3)));
        assert_eq!(parse_version("v2.5.0"), Some((2, 5, 0)));
        assert_eq!(parse_version("2.5.0-beta.1"), None);
        assert_eq!(parse_version("2.5"), None);
        assert!(is_newer("0.101.4", "0.101.3"));
        assert!(is_newer("0.102.0", "0.101.9"));
        assert!(!is_newer("0.101.3", "0.101.3"));
        assert!(!is_newer("0.101.2", "0.101.3"));
        // 10 is more than 9, not less
        assert!(is_newer("2.10.0", "2.9.0"));
        assert!(!is_newer("garbage", "1.0.0"));
        assert_eq!(node_major("v22.11.0\n"), Some(22));
        assert_eq!(first_version("2.1.3 (Claude Code)"), Some("2.1.3".into()));
        assert_eq!(first_version("codex-cli 0.58.0"), Some("0.58.0".into()));
    }

    #[test]
    fn npm_view_output_gives_the_newest_in_range() {
        // one match prints a string, several print a list
        assert_eq!(newest_in("\"0.101.3\"\n"), Some("0.101.3".into()));
        assert_eq!(newest_in("[\"0.101.0\",\"0.101.10\",\"0.101.9\"]"), Some("0.101.10".into()));
        // a pre-release never wins
        assert_eq!(newest_in("[\"2.5.0\",\"2.6.0-rc.1\"]"), Some("2.5.0".into()));
        assert_eq!(newest_in("not json"), None);
        assert_eq!(newest_in("[]"), None);
    }

    #[test]
    fn npm_errors_come_out_plain() {
        let net = "npm error code ENOTFOUND\nnpm error syscall getaddrinfo\nnpm error network request failed";
        assert_eq!(npm_error(net), "Can't reach the npm registry. Check the internet connection.");
        assert_eq!(npm_error("npm error code EPERM\nnpm error path C:\\x"), "Can't write to the agents folder.");
        assert_eq!(npm_error("npm error code ETARGET\nnpm error notarget No matching version"), "npm has no such version.");
        assert_eq!(npm_error("npm error something odd\nnpm error A complete log of this run can be found in: x\n"), "something odd");
        assert_eq!(npm_error(""), "npm failed.");
    }

    #[test]
    fn install_uses_the_pinned_range_and_no_scripts() {
        for k in [Kind::Claude, Kind::Codex] {
            let a = install_args(k, false);
            assert!(a.contains(&"--ignore-scripts".to_string()) && a.contains(&"--omit=optional".to_string()));
            assert_eq!(a.last().unwrap(), &format!("{}@{}", k.package(), range(k)));
            assert!(!a.contains(&"--dry-run".to_string()));
            assert!(install_args(k, true).contains(&"--dry-run".to_string()));
        }
        // the ranges are the ones installed now: caret on the 0.101 and 2.5 lines
        assert_eq!(range(Kind::Claude), "^0.101.0");
        assert_eq!(range(Kind::Codex), "^2.5.0");
    }

    /// A stand-in for npm that records its arguments and folder, prints progress, and fails when
    /// told to.
    #[cfg(windows)]
    fn fake_npm(dir: &Path, fail: bool) -> PathBuf {
        let p = dir.join("fake-npm.cmd");
        let body = format!(
            "@echo off\r\necho %* > \"%~dp0args.txt\"\r\ncd > \"%~dp0cwd.txt\"\r\necho http fetch GET 200 https://registry.npmjs.org/x 12ms\r\n{}",
            if fail { "echo npm error code ENOTFOUND 1>&2\r\nexit /b 1\r\n" } else { "echo added 1 package\r\nexit /b 0\r\n" }
        );
        std::fs::write(&p, body).unwrap();
        p
    }

    #[cfg(windows)]
    #[test]
    fn a_dry_run_asks_npm_for_a_dry_run_in_the_agents_folder() {
        let d = temp("dry");
        let npm = fake_npm(&d, false);
        let agents = d.join("agents");
        let mut lines = vec![];
        install_blocking(&npm, &agents, Kind::Codex, true, &mut |l| lines.push(l.to_string())).unwrap();
        let args = std::fs::read_to_string(d.join("args.txt")).unwrap();
        assert!(args.contains("--dry-run") && args.contains("@agentclientprotocol/codex-acp@^2.5.0"), "{args}");
        assert!(args.contains("--ignore-scripts") && args.contains("--omit=optional"), "{args}");
        let cwd = std::fs::read_to_string(d.join("cwd.txt")).unwrap();
        assert!(cwd.trim().ends_with("codex"), "{cwd}");
        assert!(lines.iter().any(|l| l.starts_with("http fetch")) && lines.iter().any(|l| l == "added 1 package"), "{lines:?}");
        assert!(agents.join("codex").join("package.json").is_file());
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_install_says_why_in_one_line() {
        let d = temp("fail");
        let npm = fake_npm(&d, true);
        let e = install_blocking(&npm, &d.join("agents"), Kind::Claude, false, &mut |_| {}).unwrap_err();
        assert_eq!(e, "Can't reach the npm registry. Check the internet connection.");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_installed_version_comes_from_the_package_file() {
        let d = temp("ver");
        assert_eq!(installed_version(Kind::Claude, &d), None);
        let f = d.join("claude/node_modules/@agentclientprotocol/claude-agent-acp");
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("package.json"), "{\"name\":\"x\",\"version\":\"0.101.2\"}").unwrap();
        assert_eq!(installed_version(Kind::Claude, &d), Some("0.101.2".into()));
        assert_eq!(installed_version(Kind::Codex, &d), None);
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(windows)]
    fn store(tag: &str) -> Store {
        Store::new(&format!("music-editor-test-agents-{tag}-{}", std::process::id()))
    }

    /// The key goes in Credential Manager under a test service, comes out as the agent's
    /// environment only in key mode, and is gone after Clear. Cleans up after itself.
    #[cfg(windows)]
    #[test]
    fn the_key_goes_to_the_environment_only_in_key_mode() {
        let st = store("env");
        let _ = st.delete("claude");
        let _ = st.delete("codex");
        assert_eq!(key_env(Kind::Claude, Auth::Key, &st), Err("Add an API key.".to_string()));
        assert_eq!(key_env(Kind::Claude, Auth::Subscription, &st), Ok(vec![]));
        assert!(set_key(&st, Kind::Claude, "   ").is_err());
        assert!(set_key(&st, Kind::Claude, "sk-test one two").is_err());
        set_key(&st, Kind::Claude, "  sk-test-0000  ").unwrap();
        set_key(&st, Kind::Codex, "sk-test-1111").unwrap();
        assert_eq!(key_env(Kind::Claude, Auth::Key, &st).unwrap(), vec![("ANTHROPIC_API_KEY".to_string(), "sk-test-0000".to_string())]);
        assert_eq!(
            key_env(Kind::Codex, Auth::Key, &st).unwrap(),
            vec![("CODEX_API_KEY".to_string(), "sk-test-1111".to_string()), ("OPENAI_API_KEY".to_string(), "sk-test-1111".to_string())]
        );
        // subscription mode hands the process no key even when one is stored
        assert_eq!(key_env(Kind::Claude, Auth::Subscription, &st), Ok(vec![]));
        st.delete("claude").unwrap();
        st.delete("codex").unwrap();
        assert!(!st.has("claude").unwrap() && !st.has("codex").unwrap());
        assert_eq!(key_env(Kind::Claude, Auth::Key, &st), Err("Add an API key.".to_string()));
    }

    #[cfg(windows)]
    #[test]
    fn only_openrouter_of_the_builtin_providers_takes_a_key() {
        assert_eq!(key_name("claude"), Ok("claude"));
        assert_eq!(key_name("openrouter"), Ok("openrouter"));
        assert!(key_name("ollama").is_err() && key_name("lmstudio").is_err() && key_name("x").is_err());
        let st = store("builtin");
        set_key_named(&st, "openrouter", " sk-or-test-0000 ").unwrap();
        assert_eq!(st.get("openrouter").unwrap().as_deref(), Some("sk-or-test-0000"));
        st.delete("openrouter").unwrap();
        assert_eq!(st.get("openrouter").unwrap(), None);
    }

    #[test]
    fn the_builtin_facts_carry_no_key_and_a_limit_only_for_openrouter() {
        let ch = builtin::Check { ok: false, line: "Ollama is not running.".into(), models: vec![] };
        let v = facts_json(Provider::Ollama, false, None, &ch, Some(5.0), 0.0);
        assert_eq!(v["line"], "Ollama is not running.");
        assert_eq!(v["daily_limit"], Value::Null);
        assert_eq!(v["needs_key"], false);
        let ok = builtin::Check { ok: true, line: String::new(), models: vec![] };
        let v = facts_json(Provider::OpenRouter, true, Some("qwen/qwen3-coder".into()), &ok, Some(5.0), 0.25);
        assert_eq!((v["daily_limit"].as_f64(), v["has_key"].as_bool(), v["model"].as_str()), (Some(5.0), Some(true), Some("qwen/qwen3-coder")));
        assert!(!v.to_string().contains("sk-"));
    }
}
