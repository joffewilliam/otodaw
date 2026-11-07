//! The song lock: one command at a time on a song, from any process (port of
//! tools/music/daw/songlock.py). The lock is `<song>.song.toml.lock` beside the song, made with an
//! exclusive create; it holds the owner's process id, who, the command and the time. A lock whose
//! process has ended is stale and is taken over. A lock is re-entrant for the object that holds it.

use crate::py::PyVal;
use indexmap::IndexMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub struct SongLock {
    pub path: PathBuf,
    pub who: String,
    pub what: String,
    pub timeout: f64,
    depth: u32,
}

/// Is a process still running?
pub fn pid_alive(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
        if h.is_null() {
            return GetLastError() == 5;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        if ok == 0 {
            return true;
        }
        code == 259
    }
    #[cfg(not(windows))]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
}

impl SongLock {
    pub fn new(song_path: &Path, who: &str, timeout: f64) -> SongLock {
        SongLock { path: PathBuf::from(format!("{}.lock", song_path.display())), who: who.into(), what: String::new(), timeout, depth: 0 }
    }

    pub fn read(&self) -> Option<serde_json::Value> {
        let t = std::fs::read_to_string(&self.path).ok()?;
        let t = if t.is_empty() { "{}".to_string() } else { t };
        serde_json::from_str(&t).ok()
    }

    pub fn held(&self) -> bool {
        self.depth > 0
    }

    pub fn acquire(&mut self) -> Result<(), String> {
        if self.depth > 0 {
            self.depth += 1;
            return Ok(());
        }
        let t_end = Instant::now() + Duration::from_secs_f64(self.timeout.max(0.0));
        let mut body: IndexMap<String, PyVal> = IndexMap::new();
        body.insert("pid".into(), PyVal::Int(std::process::id() as i64));
        body.insert("who".into(), PyVal::Str(self.who.clone()));
        body.insert("command".into(), PyVal::Str(self.what.clone()));
        body.insert("since".into(), PyVal::Str(crate::changes::now()));
        let body = PyVal::Dict(body).json(true);
        loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&self.path) {
                Ok(mut f) => {
                    let _ = f.write_all(body.as_bytes());
                    self.depth = 1;
                    return Ok(());
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    return Err(format!("no folder {} for the song", self.path.parent().map(|p| p.display().to_string()).unwrap_or_default()));
                }
                Err(e) => {
                    let exists = e.kind() == ErrorKind::AlreadyExists;
                    let info = if exists { self.read() } else { Some(serde_json::json!({})) };
                    let pid = info.as_ref().and_then(|i| i.get("pid")).and_then(|p| p.as_i64());
                    if let Some(pid) = pid {
                        if !pid_alive(pid) {
                            let _ = std::fs::remove_file(&self.path);
                            continue;
                        }
                    } else {
                        // no owner in it: empty (killed between making and filling it) or unreadable
                        let age = match std::fs::metadata(&self.path).and_then(|m| m.modified()) {
                            Ok(m) => SystemTime::now().duration_since(m).map(|d| d.as_secs_f64()).unwrap_or(0.0),
                            Err(_) => continue,
                        };
                        // a live process fills its lock as soon as it makes it: an empty or
                        // unreadable lock this old was left by a process killed in between
                        if age > 2.0 {
                            let _ = std::fs::remove_file(&self.path);
                            continue;
                        }
                    }
                    if Instant::now() > t_end {
                        let i = info.unwrap_or(serde_json::json!({}));
                        let g = |k: &str, d: &str| match i.get(k) {
                            None => d.to_string(),
                            Some(serde_json::Value::String(s)) => s.clone(),
                            Some(v) => PyVal::from_json(v).str(),
                        };
                        return Err(format!(
                            "the song is busy: {} is running '{}' since {} (process {}); try again when it ends",
                            g("who", "someone"),
                            g("command", "?"),
                            g("since", "?"),
                            g("pid", "?")
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    pub fn release(&mut self) -> Result<(), String> {
        if self.depth == 0 {
            return Ok(());
        }
        self.depth -= 1;
        if self.depth == 0 {
            let t_end = Instant::now() + Duration::from_secs(10);
            loop {
                match std::fs::remove_file(&self.path) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
                    Err(_) => {
                        if Instant::now() > t_end {
                            return Err(format!("could not remove the song lock {}", self.path.display()));
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        }
        Ok(())
    }
}

