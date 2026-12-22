//! API keys in Windows Credential Manager (docs/app_shell.md, part 5). A key is never written to
//! `settings.toml`, a log or the environment of this process. The agent's process gets it in its
//! own environment, at its start only (`src-tauri/src/agents.rs`).
//!
//! One credential per agent, target name `<service>/<agent>`, for example `music-editor/claude`.
//! The tests use a service of their own and delete what they make.

/// The service name of the real app.
pub const SERVICE: &str = "music-editor";

pub struct Store {
    service: String,
}

#[cfg(windows)]
mod native {
    pub type Entry = keyring::Entry;

    pub fn entry(service: &str, name: &str) -> Result<Entry, String> {
        Entry::new_with_target(&format!("{service}/{name}"), service, name).map_err(|e| e.to_string())
    }

    /// Every Credential Manager call of this process runs under this lock.
    ///
    /// Found by experiment (2026-11-08): with several threads of one process calling `CredWrite`
    /// and `CredDelete` at once, on different targets, a deleted credential sometimes came back.
    /// The delete reported success, or "not found", a read saw nothing, and the credential
    /// appeared a moment later, so `cmdkey` kept listing it. Calls made one after another never
    /// did this (0 of 200 rounds). Session persistence did not do it either, but `keyring` always
    /// writes `CRED_PERSIST_ENTERPRISE`. The app changes one key at a time, so the lock costs
    /// nothing there; the parallel tests get the same lock through `Store`.
    pub fn lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn missing(e: &keyring::Error) -> bool {
        matches!(e, keyring::Error::NoEntry)
    }
}

#[cfg(not(windows))]
mod native {
    pub struct Entry;

    pub fn entry(_: &str, _: &str) -> Result<Entry, String> {
        Err("API keys are kept in Windows Credential Manager.".into())
    }
}

impl Store {
    pub fn new(service: &str) -> Store {
        Store { service: service.to_string() }
    }

    /// The app's own store. `MUSIC_EDITOR_CREDENTIAL_SERVICE` names another service, so a test run
    /// of the app never touches the keys of the real one.
    pub fn app() -> Store {
        match std::env::var("MUSIC_EDITOR_CREDENTIAL_SERVICE") {
            Ok(s) if !s.trim().is_empty() => Store::new(s.trim()),
            _ => Store::new(SERVICE),
        }
    }

    /// Keep `secret` under `name`, replacing what was there.
    #[cfg(windows)]
    pub fn set(&self, name: &str, secret: &str) -> Result<(), String> {
        if secret.trim().is_empty() {
            return Err("The key is empty.".into());
        }
        let _one_at_a_time = native::lock();
        native::entry(&self.service, name)?
            .set_password(secret.trim())
            .map_err(|e| format!("Windows Credential Manager: {e}"))
    }

    /// The secret under `name`, or None when there is none.
    #[cfg(windows)]
    pub fn get(&self, name: &str) -> Result<Option<String>, String> {
        let _one_at_a_time = native::lock();
        match native::entry(&self.service, name)?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(e) if native::missing(&e) => Ok(None),
            Err(e) => Err(format!("Windows Credential Manager: {e}")),
        }
    }

    /// Remove the secret under `name`. Nothing there is not an error. It deletes again, for up to
    /// 5 s, while a read still finds the key, and fails if the key stays. On a busy computer
    /// Windows can show a deleted key again a moment later, so three reads in a row must miss it.
    #[cfg(windows)]
    pub fn delete(&self, name: &str) -> Result<(), String> {
        let _one_at_a_time = native::lock();
        let entry = native::entry(&self.service, name)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut gone = 0;
        loop {
            match entry.delete_credential() {
                Ok(()) => {}
                Err(e) if native::missing(&e) => {}
                Err(e) => return Err(format!("Windows Credential Manager: {e}")),
            }
            match entry.get_password() {
                Err(e) if native::missing(&e) => {
                    gone += 1;
                    if gone == 3 {
                        return Ok(());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
                Err(e) => return Err(format!("Windows Credential Manager: {e}")),
                Ok(_) if std::time::Instant::now() >= deadline => {
                    return Err("Windows Credential Manager kept the key after a delete.".into());
                }
                Ok(_) => {
                    gone = 0;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
        }
    }

    #[cfg(not(windows))]
    pub fn set(&self, name: &str, _: &str) -> Result<(), String> {
        native::entry(&self.service, name).map(|_| ())
    }

    #[cfg(not(windows))]
    pub fn get(&self, name: &str) -> Result<Option<String>, String> {
        native::entry(&self.service, name).map(|_| None)
    }

    #[cfg(not(windows))]
    pub fn delete(&self, name: &str) -> Result<(), String> {
        native::entry(&self.service, name).map(|_| ())
    }

    /// Is there a secret under `name`?
    pub fn has(&self, name: &str) -> Result<bool, String> {
        self.get(name).map(|s| s.is_some())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A service name no real credential has, so a test never touches the user's keys.
    fn store(tag: &str) -> (Store, String) {
        let service = format!("music-editor-test-{tag}-{}", std::process::id());
        (Store::new(&service), service)
    }

    #[test]
    fn a_key_is_kept_read_replaced_and_deleted() {
        let (s, _) = store("one");
        let name = "claude";
        s.delete(name).unwrap();
        assert_eq!(s.get(name).unwrap(), None);
        assert!(!s.has(name).unwrap());
        s.set(name, "sk-test-first").unwrap();
        assert_eq!(s.get(name).unwrap().as_deref(), Some("sk-test-first"));
        assert!(s.has(name).unwrap());
        s.set(name, "  sk-test-second\n").unwrap();
        assert_eq!(s.get(name).unwrap().as_deref(), Some("sk-test-second"));
        s.delete(name).unwrap();
        assert_eq!(s.get(name).unwrap(), None);
        // deleting again is fine
        s.delete(name).unwrap();
    }

    #[test]
    fn each_agent_has_its_own_key_and_an_empty_key_is_refused() {
        let (s, _) = store("two");
        s.set("claude", "sk-test-a").unwrap();
        s.set("codex", "sk-test-b").unwrap();
        assert_eq!(s.get("claude").unwrap().as_deref(), Some("sk-test-a"));
        assert_eq!(s.get("codex").unwrap().as_deref(), Some("sk-test-b"));
        assert!(s.set("claude", "   ").is_err());
        assert_eq!(s.get("claude").unwrap().as_deref(), Some("sk-test-a"));
        s.delete("claude").unwrap();
        s.delete("codex").unwrap();
    }

    /// What `cmdkey /list:<target>` prints. It is another process, and its list can trail the
    /// API by a moment when the machine is busy, so a caller that expects a change polls.
    fn cmdkey_list(target: &str) -> String {
        let out = std::process::Command::new("cmdkey").arg(format!("/list:{target}")).output().unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// Poll `cmdkey` until its text satisfies `ok`, up to 30 s; the last text either way.
    fn cmdkey_until(target: &str, ok: impl Fn(&str) -> bool) -> String {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let text = cmdkey_list(target);
            if ok(&text) || std::time::Instant::now() >= deadline {
                return text;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Threads of one process set and delete at once; every deleted key must be gone from the API
    /// and from `cmdkey`. Without the lock in `Store` this left keys behind.
    #[test]
    fn parallel_deletes_leave_nothing_behind() {
        let left: Vec<String> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|k| {
                    scope.spawn(move || {
                        let mut left = Vec::new();
                        for i in 0..15 {
                            let (s, service) = store(&format!("par{k}x{i}"));
                            let target = format!("{service}/claude");
                            s.set("claude", "sk-test-p").unwrap();
                            s.delete("claude").unwrap();
                            if s.get("claude").unwrap().is_some() {
                                left.push(format!("{target} (API)"));
                            } else if !cmdkey_until(&target, |t| t.contains("NONE")).contains("NONE") {
                                left.push(format!("{target} (cmdkey)"));
                            }
                            s.delete("claude").unwrap();
                        }
                        left
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
        });
        assert!(left.is_empty(), "keys left after delete: {left:?}");
    }

    /// The credential is in Windows Credential Manager under the target name, not in a file.
    #[test]
    fn the_target_name_is_service_slash_agent() {
        let (s, service) = store("target");
        let target = format!("{service}/claude");
        s.set("claude", "sk-test-c").unwrap();
        let text = cmdkey_until(&target, |t| t.contains(&target));
        let kept = text.contains(&target);
        let leaked = text.contains("sk-test-c");
        // remove it before any assertion, so a failure leaves nothing behind
        s.delete("claude").unwrap();
        assert!(kept, "cmdkey never listed {target}: {text}");
        assert!(!leaked, "cmdkey never shows the secret");
        // the API sees the delete at once; cmdkey's list may trail it, so it is polled
        assert_eq!(s.get("claude").unwrap(), None);
        let after = cmdkey_until(&target, |t| t.contains("NONE"));
        assert!(after.contains("NONE"), "{after}");
    }
}
