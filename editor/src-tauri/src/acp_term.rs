//! The small sign-in terminal: runs an agent's own login command in a pseudo console (ConPTY on
//! Windows), passes its output to the web UI's xterm.js and the user's keys back. The app only
//! moves bytes between the two; it never reads, keeps or forwards what is typed or shown.

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

pub enum TermEvent {
    Data(String),
    Exit(i32),
}

pub struct Term {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    _job: crate::acp::Job,
}

impl Term {
    /// Start `program args` in a terminal of `cols` x `rows`. `on` gets the output and, last,
    /// the exit code.
    pub fn start(
        program: &Path,
        args: &[String],
        env: &[(String, String)],
        cwd: &Path,
        cols: u16,
        rows: u16,
        on: Arc<dyn Fn(TermEvent) + Send + Sync>,
    ) -> Result<Term, String> {
        let pair = native_pty_system()
            .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(|e| e.to_string())?;
        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.cwd(cwd);
        let mut child = pair.slave.spawn_command(cmd).map_err(|e| format!("{}: {e}", program.display()))?;
        drop(pair.slave);
        let job = crate::acp::Job::new();
        if let Some(pid) = child.process_id() {
            job.add(pid);
        }
        let killer = child.clone_killer();
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        // ConPTY keeps the output open after the program ends, until the console closes, so the
        // end comes from waiting on the program; the short pause lets its last output through
        let on_exit = on.clone();
        std::thread::spawn(move || {
            let c = child.wait().map(|s| s.exit_code() as i32).unwrap_or(-1);
            std::thread::sleep(std::time::Duration::from_millis(200));
            on_exit(TermEvent::Exit(c));
        });
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut carry: Vec<u8> = vec![];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        carry.extend_from_slice(&buf[..n]);
                        // pass whole UTF-8 characters only; keep a split one for the next read
                        let cut = match std::str::from_utf8(&carry) {
                            Ok(_) => carry.len(),
                            Err(e) if e.error_len().is_none() => e.valid_up_to(),
                            Err(_) => carry.len(),
                        };
                        let text = String::from_utf8_lossy(&carry[..cut]).into_owned();
                        carry.drain(..cut);
                        if !text.is_empty() {
                            on(TermEvent::Data(text));
                        }
                    }
                }
            }
        });
        Ok(Term { master: pair.master, writer, killer, _job: job })
    }

    pub fn write(&mut self, data: &str) -> Result<(), String> {
        self.writer.write_all(data.as_bytes()).and_then(|_| self.writer.flush()).map_err(|e| e.to_string())
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::{find, login_command, Kind};
    use std::sync::Mutex;

    /// The sign-in terminal runs the adapter's terminal auth command shape (`<adapter> --cli ...`)
    /// and shows its output. `--version` stands in for `auth login`, so nothing signs in or out.
    #[test]
    fn runs_the_adapter_cli_in_a_terminal() {
        if !crate::acp::tests::installed(&[Kind::Claude]) {
            return;
        }
        let agents = editor_core::settings::Settings::load().unwrap().tools.join("agents");
        let l = find(Kind::Claude, &agents).unwrap();
        let methods = vec![serde_json::json!({"id": "claude-ai-login", "type": "terminal", "args": ["--cli", "--version"]})];
        let (program, args, env) = login_command(&l, &methods);
        let out = Arc::new(Mutex::new(String::new()));
        let exit = Arc::new(Mutex::new(None));
        let (o, x) = (out.clone(), exit.clone());
        let mut t = Term::start(
            &program,
            &args,
            &env,
            &std::env::temp_dir(),
            80,
            24,
            Arc::new(move |e| match e {
                TermEvent::Data(s) => o.lock().unwrap().push_str(&s),
                TermEvent::Exit(c) => *x.lock().unwrap() = Some(c),
            }),
        )
        .unwrap();
        t.resize(100, 30);
        let t0 = std::time::Instant::now();
        while exit.lock().unwrap().is_none() && t0.elapsed().as_secs() < 30 {
            answer_cursor_query(&mut t, &out);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let text = out.lock().unwrap().clone();
        assert_eq!(*exit.lock().unwrap(), Some(0), "{text}");
        assert!(text.contains("Claude Code"), "{text:?}");
    }

    /// ConPTY asks where the cursor is (ESC [6n) and waits for the answer; xterm.js gives it in
    /// the app. Here the test answers.
    fn answer_cursor_query(t: &mut Term, out: &Arc<Mutex<String>>) {
        let mut o = out.lock().unwrap();
        if let Some(i) = o.find("\x1b[6n") {
            o.replace_range(i..i + 4, "");
            drop(o);
            t.write("\x1b[1;1R").unwrap();
        }
    }

    /// Keys typed in the terminal reach the program.
    #[test]
    fn keys_reach_the_program() {
        let out = Arc::new(Mutex::new(String::new()));
        let o = out.clone();
        let cmd = crate::acp::on_path("cmd").expect("cmd.exe");
        let mut t = Term::start(&cmd, &["/q".into(), "/k".into()], &[], &std::env::temp_dir(), 80, 24, Arc::new(move |e| {
            if let TermEvent::Data(s) = e {
                o.lock().unwrap().push_str(&s)
            }
        }))
        .unwrap();
        let t0 = std::time::Instant::now();
        let mut typed = false;
        while out.lock().unwrap().matches("pasted-code-42").count() < 2 && t0.elapsed().as_secs() < 10 {
            answer_cursor_query(&mut t, &out);
            if !typed && t0.elapsed().as_millis() > 500 {
                t.write("echo pasted-code-42\r").unwrap();
                typed = true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // the echo of the typed line and the program's own output
        let text = out.lock().unwrap().clone();
        assert!(text.matches("pasted-code-42").count() >= 2, "{text:?}");
        t.write("exit\r").unwrap();
    }
}
