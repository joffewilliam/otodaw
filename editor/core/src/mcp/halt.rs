//! The stop for agents that reached today's spending limit (docs/app_shell.md part 5). While it is
//! set, `run` refuses every new batch with its line, so a batch either runs whole or not at all.
//! A batch that already started is left to finish: the app waits for `running` to reach zero
//! before it ends the agent's turn, so the song is as it was after the last whole batch.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Halt {
    reason: Arc<Mutex<Option<String>>>,
    running: Arc<AtomicUsize>,
}

/// Counts a `run` call as running while it is alive.
pub(super) struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Halt {
    pub fn new() -> Halt {
        Halt::default()
    }

    /// Refuse new batches with `line`; None lets them run again.
    pub fn set(&self, line: Option<String>) {
        *self.reason.lock().unwrap() = line;
    }

    pub fn reason(&self) -> Option<String> {
        self.reason.lock().unwrap().clone()
    }

    /// How many `run` calls are applying a batch now.
    pub fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }

    /// Start a batch: refused with the line while the stop is set. The check and the count are
    /// under one lock, so a batch can't start after `set` has returned.
    pub(super) fn start(&self) -> Result<Running, String> {
        let r = self.reason.lock().unwrap();
        if let Some(line) = r.as_ref() {
            return Err(line.clone());
        }
        self.running.fetch_add(1, Ordering::SeqCst);
        Ok(Running(self.running.clone()))
    }

    /// Wait until no batch is running, up to `max`. Returns whether none is.
    pub fn wait_idle(&self, max: std::time::Duration) -> bool {
        let t0 = std::time::Instant::now();
        while self.running() > 0 {
            if t0.elapsed() >= max {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_stop_refuses_new_batches_and_counts_running_ones() {
        let h = Halt::new();
        let a = h.start().unwrap();
        assert_eq!(h.running(), 1);
        h.set(Some("Today's limit of $1.00 is reached.".into()));
        assert_eq!(h.start().err().as_deref(), Some("Today's limit of $1.00 is reached."));
        // the batch that started still runs, and is waited for
        assert!(!h.wait_idle(std::time::Duration::from_millis(30)));
        drop(a);
        assert!(h.wait_idle(std::time::Duration::from_millis(30)));
        h.set(None);
        let b = h.start().unwrap();
        assert_eq!(h.running(), 1);
        drop(b);
        assert_eq!(h.running(), 0);
    }
}
