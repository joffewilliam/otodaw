//! Reopening the song after the app was killed or crashed (docs/app_shell.md, "After a crash").
//!
//! While the app runs it keeps `running\<pid>.toml` in the settings folder with the open song.
//! A clean exit removes it. At start, a file whose process is gone means that run ended without
//! exiting: the start screen offers to reopen its song. Every finished command is already in the
//! song file (`music_model::durable`), so reopening it is all the recovery a song needs.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Recovery {
    file: PathBuf,
    /// The song the last unclean run had open, until the user answers.
    offer: Mutex<Option<PathBuf>>,
}

fn folder(settings_file: &Path) -> PathBuf {
    settings_file.parent().map(Path::to_path_buf).unwrap_or_default().join("running")
}

fn read(f: &Path) -> Option<(i64, Option<PathBuf>, i64)> {
    let t = std::fs::read_to_string(f).ok()?.parse::<toml::Table>().ok()?;
    let pid = t.get("pid")?.as_integer()?;
    let song = t.get("song").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).map(PathBuf::from);
    let at = t.get("at").and_then(|v| v.as_integer()).unwrap_or(0);
    Some((pid, song, at))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Recovery {
    /// Look for runs that ended without exiting (and remove their files), then mark this run.
    pub fn start(settings_file: &Path) -> Recovery {
        let dir = folder(settings_file);
        let me = std::process::id() as i64;
        let mut newest: Option<(i64, PathBuf)> = None;
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.filter_map(|e| e.ok()) {
                let p = e.path();
                if p.extension().map(|x| x != "toml").unwrap_or(true) {
                    let _ = std::fs::remove_file(&p); // a temp file a kill left
                    continue;
                }
                match read(&p) {
                    Some((pid, _, _)) if pid != me && music_model::lock::pid_alive(pid) => continue, // another window
                    Some((_, Some(song), at)) => {
                        if song.is_file() && newest.as_ref().map(|(t, _)| at > *t).unwrap_or(true) {
                            newest = Some((at, song));
                        }
                        let _ = std::fs::remove_file(&p);
                    }
                    _ => {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
        let r = Recovery { file: dir.join(format!("{me}.toml")), offer: Mutex::new(newest.map(|(_, s)| s)) };
        r.set_song(None);
        r
    }

    /// The open song changed (None: the start screen).
    pub fn set_song(&self, song: Option<&Path>) {
        let mut t = toml::Table::new();
        t.insert("pid".into(), toml::Value::Integer(std::process::id() as i64));
        t.insert("song".into(), toml::Value::String(song.map(|s| s.to_string_lossy().to_string()).unwrap_or_default()));
        t.insert("at".into(), toml::Value::Integer(now()));
        if let Some(d) = self.file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let text = toml::to_string(&t).unwrap_or_default();
        if let Err(e) = music_model::durable::write_beside(&self.file, text.as_bytes()) {
            eprintln!("recovery: {e}");
        }
    }

    /// A clean exit.
    pub fn exit(&self) {
        let _ = std::fs::remove_file(&self.file);
    }

    /// Take the offer away (answered, or a song opened another way).
    pub fn clear(&self) {
        *self.offer.lock().unwrap() = None;
    }

    pub fn offer(&self) -> Option<PathBuf> {
        self.offer.lock().unwrap().clone().filter(|p| p.is_file())
    }
}

/// The song to offer after an unclean exit: `{ path, name }`, or null.
#[tauri::command]
pub fn recovery_offer(r: tauri::State<Recovery>) -> Value {
    match r.offer() {
        Some(p) => {
            let name = p.file_name().map(|n| n.to_string_lossy().trim_end_matches(".song.toml").to_string()).unwrap_or_default();
            json!({ "path": p.to_string_lossy(), "name": name })
        }
        None => Value::Null,
    }
}

#[tauri::command]
pub fn recovery_clear(r: tauri::State<Recovery>) {
    r.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("recovery-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_run_that_did_not_exit_offers_its_song_once() {
        let d = temp("offer");
        let settings = d.join("settings.toml");
        let song = d.join("riddim_01.song.toml");
        std::fs::write(&song, "[song]\n").unwrap();
        std::fs::create_dir_all(folder(&settings)).unwrap();
        // a dead process (no such pid) that had the song open
        std::fs::write(folder(&settings).join("4294967000.toml"), format!("pid = 4294967000\nsong = {:?}\nat = 5\n", song.to_string_lossy())).unwrap();
        std::fs::write(folder(&settings).join("4294967000.toml.tmp"), "half").unwrap();
        let r = Recovery::start(&settings);
        assert_eq!(r.offer(), Some(song.clone()));
        assert!(!folder(&settings).join("4294967000.toml").exists());
        assert!(!folder(&settings).join("4294967000.toml.tmp").exists());
        r.set_song(Some(&song));
        assert_eq!(read(&r.file).unwrap().1, Some(song.clone()));
        // a clean exit leaves nothing to offer next time
        r.exit();
        assert_eq!(Recovery::start(&settings).offer(), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_clean_exit_or_the_start_screen_offers_nothing() {
        let d = temp("clean");
        let settings = d.join("settings.toml");
        std::fs::create_dir_all(folder(&settings)).unwrap();
        std::fs::write(folder(&settings).join("4294967001.toml"), "pid = 4294967001\nsong = \"\"\nat = 5\n").unwrap();
        let r = Recovery::start(&settings);
        assert_eq!(r.offer(), None);
        // a song that is gone is not offered
        std::fs::write(folder(&settings).join("4294967002.toml"), "pid = 4294967002\nsong = \"D:/no/such.song.toml\"\nat = 5\n").unwrap();
        assert_eq!(Recovery::start(&settings).offer(), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
