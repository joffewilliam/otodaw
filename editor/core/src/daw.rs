//! Runs commands through the command layer (`tools/music/daw/daw.py`) and waits for them, for the
//! app's own changes: a new project, BPM and key from the top bar, undo, import, render and check.
//! Every change to a song file goes through here or through the MCP server's run tool, never
//! straight to the file (docs/editor.md, part 1).

use crate::settings::Settings;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// What a run printed, and whether every command worked.
#[derive(Debug, Clone)]
pub struct Output {
    pub text: String,
    pub ok: bool,
}

impl Output {
    /// The first error line (`  error: ...` in a batch), or the last line.
    pub fn error_line(&self) -> String {
        let lines: Vec<&str> = self.text.lines().collect();
        if let Some(l) = lines.iter().find(|l| l.trim_start().starts_with("error:")) {
            return l.trim_start().trim_start_matches("error:").trim().to_string();
        }
        lines.last().map(|l| l.trim().to_string()).unwrap_or_default()
    }
}

/// `python -I daw.py --who <who> <song> -` with `commands` (one per line) on stdin.
pub fn run(settings: &Settings, song: &Path, who: &str, commands: &str) -> Result<Output, String> {
    let python = settings.python();
    if !python.exists() {
        return Err(format!("No Python at {}. Run setup.py.", python.display()));
    }
    let script = settings.code.join("tools").join("music").join("daw").join("daw.py");
    let mut cmd = Command::new(&python);
    cmd.arg("-I").arg(&script).arg("--who").arg(who).arg(song).arg("-");
    cmd.current_dir(&settings.code)
        .env("MUSIC_SETTINGS", crate::settings::settings_file())
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("Starting daw.py: {e}"))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let input = commands.to_string();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let out = child.wait_with_output().map_err(|e| format!("daw.py: {e}"))?;
    let _ = writer.join();
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n").trim_end().to_string();
    match out.status.code() {
        Some(0) => Ok(Output { text, ok: true }),
        Some(1) => Ok(Output { text, ok: false }),
        code => {
            let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
            let tail: Vec<&str> = err.trim_end().lines().rev().take(6).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            Err(format!("daw.py stopped (exit {}): {}", code.map(|c| c.to_string()).unwrap_or("none".into()), tail.join("\n")))
        }
    }
}

/// A value for a `key=value` token: quoted, since keys hold spaces ("F minor").
pub fn quote(v: &str) -> String {
    if !v.contains('"') {
        format!("\"{v}\"")
    } else {
        format!("'{v}'")
    }
}
