//! The render worker process (tools/music/daw/worker.py): started by the editor, one JSON object
//! per line on its stdin and stdout.

use crossbeam_channel::{unbounded, Receiver};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};

pub struct Worker {
    child: Child,
    stdin: ChildStdin,
    /// Replies, in the order the worker sends them. Disconnects when the worker exits.
    pub events: Receiver<Value>,
    next_id: u64,
}

impl Worker {
    /// python worker.py [--out out_dir], run in the code folder; stderr goes to `log`.
    pub fn start(python: &Path, script: &Path, code: &Path, out_dir: Option<&Path>, log: &Path) -> Result<Worker, String> {
        if !python.exists() {
            return Err(format!("no Python at {}", python.display()));
        }
        if let Some(d) = log.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let err = std::fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
        let mut cmd = Command::new(python);
        cmd.arg(script).current_dir(code).env("PYTHONIOENCODING", "utf-8");
        if let Some(d) = out_dir {
            cmd.arg("--out").arg(d);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::from(err));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(|e| format!("starting the render worker: {e}"))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = unbounded();
        std::thread::Builder::new()
            .name("worker-replies".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if line.trim().is_empty() {
                        continue;
                    }
                    let v = serde_json::from_str(&line).unwrap_or_else(|e| json!({"event": "error", "error": format!("bad reply: {e}: {line}")}));
                    if tx.send(v).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Worker { child, stdin, events: rx, next_id: 1 })
    }

    /// Send a request; an "id" is added. Returns the id.
    pub fn send(&mut self, mut req: Value) -> Result<u64, String> {
        let id = self.next_id;
        self.next_id += 1;
        req["id"] = json!(id);
        let mut line = req.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).and_then(|_| self.stdin.flush()).map_err(|e| format!("render worker: {e}"))?;
        Ok(id)
    }

    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"{\"op\": \"quit\"}\n");
        let _ = self.stdin.flush();
        for _ in 0..50 {
            if !self.running() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
