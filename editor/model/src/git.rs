//! Commit one song's own files to the git repository that holds the song folder (port of
//! tools/music/daw/songgit.py). Only the given files go in the commit (`git commit --only`), so
//! other staged or changed files stay as they are. Hooks run as usual. Nothing is pushed.

use crate::py;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(args: &[&str], cwd: &Path) -> std::io::Result<Output> {
    let mut c = Command::new("git");
    c.args(args).current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.output()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).to_string()
}

/// A program's own way to commit (the editor commits with libgit2, no Git installed and no
/// hooks): same arguments and result as `commit`.
pub type Committer = fn(&[PathBuf], &str) -> (Option<String>, String);

static COMMITTER: std::sync::OnceLock<Committer> = std::sync::OnceLock::new();

/// Set once at start by a program that commits its own way (the editor). `done` and `pick` then
/// commit through it; without it they run `git`.
pub fn set_committer(f: Committer) {
    let _ = COMMITTER.set(f);
}

/// commit(files, message) -> (short hash or None, what happened).
pub fn commit(files: &[PathBuf], message: &str) -> (Option<String>, String) {
    if let Some(f) = COMMITTER.get() {
        return f(files, message);
    }
    let files: Vec<PathBuf> = files.iter().map(|f| crate::paths::resolve(f)).collect();
    let folder = files[0].parent().unwrap().to_path_buf();
    let top = match git(&["rev-parse", "--show-toplevel"], &folder) {
        Ok(o) => o,
        Err(_) => return (None, "git is not installed; nothing committed".into()),
    };
    if !top.status.success() {
        return (None, format!("{} is not in a git repository; nothing committed", folder.display()));
    }
    let mut names: Vec<String> = vec![];
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let tracked = git(&["ls-files", "--error-unmatch", "--", &name], &folder).map(|o| o.status.success()).unwrap_or(false);
        if f.exists() || tracked {
            names.push(name);
        }
    }
    if names.is_empty() {
        return (None, "no song files to commit".into());
    }
    let mut args: Vec<&str> = vec!["add", "-A", "--"];
    args.extend(names.iter().map(|s| s.as_str()));
    let r = git(&args, &folder).unwrap();
    if !r.status.success() {
        let msg = if !r.stderr.is_empty() { text(&r.stderr) } else { text(&r.stdout) };
        let lines: Vec<String> = py::splitlines(py::strip(&msg)).iter().map(|s| s.to_string()).collect();
        let last: Vec<String> = lines.last().cloned().into_iter().collect();
        return (None, format!("git add failed: {}", py::repr_list_s(&last)));
    }
    let mut args: Vec<&str> = vec!["diff", "--cached", "--name-only", "--"];
    args.extend(names.iter().map(|s| s.as_str()));
    let staged = text(&git(&args, &folder).unwrap().stdout);
    if py::strip(&staged).is_empty() {
        return (None, "nothing to commit: the song files match the last commit".into());
    }
    let mut args: Vec<&str> = vec!["commit", "-q", "-m", message, "--only", "--"];
    args.extend(names.iter().map(|s| s.as_str()));
    let r = git(&args, &folder).unwrap();
    if !r.status.success() {
        let msg = if !r.stderr.is_empty() { text(&r.stderr) } else { text(&r.stdout) };
        let tail = py::splitlines(py::strip(&msg)).last().map(|s| s.to_string()).unwrap_or_else(|| r.status.code().unwrap_or(1).to_string());
        return (None, format!("git commit failed: {tail}"));
    }
    let h = py::strip(&text(&git(&["rev-parse", "--short", "HEAD"], &folder).unwrap().stdout)).to_string();
    let inn: Vec<&str> = names.iter().filter(|n| staged.contains(n.as_str())).map(|s| s.as_str()).collect();
    (Some(h.clone()), format!("committed {} ({})", h, inn.join(", ")))
}
