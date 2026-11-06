//! The projects folder as a Git repository or a plain folder (docs/app_shell.md, parts 2 and 7):
//! what the onboarding step and the Settings > Versions section need. The app makes the repository
//! itself (`project::init_repo`, libgit2, nothing installed). A private GitHub copy is made with
//! the GitHub CLI (`gh`) when it is signed in; the app never reads the CLI's token.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The GitHub CLI: `MUSIC_EDITOR_GH` (a program path, for tests), else `gh` on PATH or in its
/// default install folder.
pub fn gh_program() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MUSIC_EDITOR_GH") {
        return Some(PathBuf::from(p)).filter(|p| !p.as_os_str().is_empty());
    }
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Ok(pf) = std::env::var("ProgramFiles") {
        dirs.push(PathBuf::from(pf).join("GitHub CLI"));
    }
    dirs.iter().flat_map(|d| exts.iter().map(move |e| d.join(format!("gh{e}")))).find(|p| p.is_file())
}

/// Run a program with no window and a time limit. Returns the exit code and its output.
fn run(program: &Path, args: &[&str], cwd: Option<&Path>, secs: u64) -> Result<(i32, String), String> {
    use std::io::Read;
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // never wait for a password or a browser
    c.env("GH_PROMPT_DISABLED", "1").env("GIT_TERMINAL_PROMPT", "0").env("NO_COLOR", "1");
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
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
    let t0 = Instant::now();
    let code = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st.code().unwrap_or(-1);
        }
        if t0.elapsed() > Duration::from_secs(secs) {
            let _ = child.kill();
            return Err(format!("{} did not answer in {secs} s.", program.display()));
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let mut text = t_out.join().unwrap_or_default();
    text.push_str(&t_err.join().unwrap_or_default());
    Ok((code, text))
}

/// Is the GitHub CLI signed in to github.com? (`gh auth status` exits 0.)
pub fn github_connected() -> bool {
    let Some(gh) = gh_program() else { return false };
    matches!(run(&gh, &["auth", "status", "--hostname", "github.com"], None, 20), Ok((0, _)))
}

/// The nearest folder at or above `p` that exists.
fn existing(p: &Path) -> Option<&Path> {
    p.ancestors().find(|a| a.is_dir())
}

/// What the projects folder is now: `inside` a repository (this folder or one above it), `own`
/// when the repository's top folder is this folder, and the address of its `origin` remote.
pub fn status(folder: &Path) -> Value {
    let repo = existing(folder).and_then(crate::project::repo_for);
    let Some(repo) = repo else {
        return json!({ "inside": false, "own": false, "top": null, "remote": null });
    };
    let top = repo.workdir().map(|w| w.to_path_buf());
    let same = |a: &Path, b: &Path| a.canonicalize().ok().is_some_and(|x| b.canonicalize().ok().is_some_and(|y| x == y));
    let own = top.as_deref().is_some_and(|t| same(t, folder));
    let remote = repo.find_remote("origin").ok().and_then(|r| r.url().map(String::from));
    json!({ "inside": true, "own": own, "top": top.map(|t| crate::settings::posix(&t)), "remote": remote })
}

/// Make `folder` a repository (libgit2), unless it already is inside one.
pub fn make_local(folder: &Path) -> Result<(), String> {
    if existing(folder).and_then(crate::project::repo_for).is_some() {
        return Ok(());
    }
    crate::project::init_repo(folder)
}

/// Make `folder` a repository and a private GitHub copy of it, and return the copy's address. The
/// copy is made by the GitHub CLI, signed in as the user; nothing is pushed yet.
pub fn make_with_github(folder: &Path) -> Result<String, String> {
    let gh = gh_program().ok_or("The GitHub CLI is not installed.")?;
    make_local(folder)?;
    if let Some(url) = status(folder)["remote"].as_str() {
        return Ok(url.to_string());
    }
    let src = folder.to_string_lossy().to_string();
    let (code, text) = run(&gh, &["repo", "create", "music-projects", "--private", "--source", &src, "--remote", "origin"], Some(folder), 90)?;
    if code != 0 {
        return Err(first_line(&text, "GitHub could not make the repository."));
    }
    let url = status(folder)["remote"].as_str().map(String::from);
    url.or_else(|| text.lines().map(str::trim).find(|l| l.starts_with("https://")).map(String::from)).ok_or_else(|| "GitHub made the repository but gave no address.".into())
}

fn first_line(text: &str, fallback: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).map(String::from).unwrap_or_else(|| fallback.to_string())
}

/// The one line to run yourself.
pub fn command_line(folder: &Path) -> String {
    format!("git init \"{}\"", folder.display())
}

/// What the agent is asked to do when Git is not connected to GitHub.
pub fn agent_prompt(folder: &Path) -> String {
    format!(
        "Make the folder \"{}\" a Git repository: create the folder if it does not exist, then run `git init` in it. \
         Do nothing else, and do not push anywhere. Tell me when it is done.",
        folder.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("repo-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_plain_folder_becomes_a_repository_once() {
        let d = dir("local");
        let f = d.join("Music editor");
        let before = status(&f);
        // a temp folder may itself be inside a repository on a developer PC; only the plain case checks "own"
        assert_eq!(before["own"], false);
        if before["inside"] == false {
            make_local(&f).unwrap();
            let s = status(&f);
            assert_eq!((s["inside"].clone(), s["own"].clone()), (json!(true), json!(true)));
            assert!(f.join(".git").is_dir() && f.join(".gitignore").is_file());
            // again: nothing changes, no error
            make_local(&f).unwrap();
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_folder_inside_a_repository_needs_nothing() {
        let d = dir("inside");
        git2::Repository::init(&d).unwrap();
        let f = d.join("projects");
        std::fs::create_dir_all(&f).unwrap();
        let s = status(&f);
        assert_eq!((s["inside"].clone(), s["own"].clone()), (json!(true), json!(false)));
        make_local(&f).unwrap();
        assert!(!f.join(".git").exists(), "no second repository inside the first");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_command_and_the_prompt_name_the_folder() {
        let f = Path::new("C:/Users/me/Documents/Music editor");
        assert_eq!(command_line(f), "git init \"C:/Users/me/Documents/Music editor\"");
        let p = agent_prompt(f);
        assert!(p.contains("C:/Users/me/Documents/Music editor") && p.contains("git init") && p.contains("do not push"));
    }

    /// A stand-in for the GitHub CLI: signed in, and it makes the "remote" by running `git remote add`.
    #[cfg(windows)]
    fn fake_gh(d: &Path, signed_in: bool) -> PathBuf {
        let p = d.join("gh.cmd");
        let body = if signed_in {
            "@echo off\r\nif \"%1\"==\"auth\" exit /b 0\r\nif \"%1\"==\"repo\" (\r\n  git -C \"%~6\" remote add origin https://github.com/test/music-projects.git\r\n  echo https://github.com/test/music-projects\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n"
        } else {
            "@echo off\r\necho You are not logged in\r\nexit /b 1\r\n"
        };
        std::fs::write(&p, body).unwrap();
        p
    }

    /// The GitHub paths run against a stand-in `gh`, never the real account. The environment
    /// variable is process-wide, so one test sets it for both cases.
    #[cfg(windows)]
    #[test]
    fn github_connected_follows_the_cli_and_the_copy_gets_an_address() {
        let d = dir("gh");
        std::env::set_var("MUSIC_EDITOR_GH", fake_gh(&d, false));
        assert!(!github_connected());
        std::env::set_var("MUSIC_EDITOR_GH", fake_gh(&d, true));
        assert!(github_connected());
        let f = d.join("projects");
        if status(&f)["inside"] == false {
            let url = make_with_github(&f).unwrap();
            assert_eq!(url, "https://github.com/test/music-projects.git");
            assert_eq!(status(&f)["remote"], "https://github.com/test/music-projects.git");
            // a second run keeps the address and makes nothing new
            assert_eq!(make_with_github(&f).unwrap(), url);
        }
        std::env::set_var("MUSIC_EDITOR_GH", d.join("missing.cmd"));
        assert!(!github_connected());
        std::env::remove_var("MUSIC_EDITOR_GH");
        let _ = std::fs::remove_dir_all(d);
    }
}
