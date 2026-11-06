//! Chat messages the user sends while the agent works.

use std::sync::{Arc, Mutex};

/// A queue of the user's chat messages that wait for the agent.
///
/// The chat (the ACP side) calls [`Inbox::push`] for each message the user sends while the
/// agent's turn is running. The MCP server's `run` tool calls [`Inbox::drain`] after each batch
/// and puts the messages after the batch output, so the agent reads them at its next batch.
///
/// At the end of a turn, the chat calls [`Inbox::drain`] too: whatever is left was not read by
/// the agent, and goes into the next prompt.
///
/// Cloning gives another handle to the same queue. All methods are safe to call from any
/// thread.
#[derive(Clone, Debug, Default)]
pub struct Inbox {
    q: Arc<Mutex<Vec<String>>>,
}

impl Inbox {
    pub fn new() -> Inbox {
        Inbox::default()
    }

    /// Add one message. Empty or blank text is ignored.
    pub fn push(&self, text: impl Into<String>) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        self.q.lock().unwrap_or_else(|e| e.into_inner()).push(text);
    }

    /// Take all waiting messages, oldest first. The queue is empty afterwards.
    pub fn drain(&self) -> Vec<String> {
        std::mem::take(&mut *self.q.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Number of waiting messages.
    pub fn len(&self) -> usize {
        self.q.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The text `run` appends after its output: nothing when no message waits.
pub(crate) fn wrote_while_you_worked(msgs: &[String]) -> Option<String> {
    match msgs {
        [] => None,
        [one] => Some(format!("The user wrote while you worked: {}", one.trim())),
        many => {
            let mut s = String::from("The user wrote while you worked:");
            for m in many {
                let mut lines = m.trim().lines();
                s.push_str("\n- ");
                s.push_str(lines.next().unwrap_or(""));
                for l in lines {
                    s.push_str("\n  ");
                    s.push_str(l);
                }
            }
            Some(s)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_and_drain_in_order_once() {
        let a = Inbox::new();
        let b = a.clone();
        a.push("first");
        b.push("  ");
        b.push("second");
        assert_eq!(a.len(), 2);
        assert_eq!(b.drain(), vec!["first".to_string(), "second".to_string()]);
        assert!(a.is_empty());
        assert!(a.drain().is_empty());
    }

    #[test]
    fn push_from_many_threads() {
        let a = Inbox::new();
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let a = a.clone();
                std::thread::spawn(move || (0..100).for_each(|j| a.push(format!("{i}.{j}"))))
            })
            .collect();
        hs.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(a.drain().len(), 800);
    }

    #[test]
    fn message_text() {
        assert_eq!(wrote_while_you_worked(&[]), None);
        assert_eq!(wrote_while_you_worked(&["hats too loud ".into()]).unwrap(), "The user wrote while you worked: hats too loud");
        assert_eq!(
            wrote_while_you_worked(&["one".into(), "two\nlines".into()]).unwrap(),
            "The user wrote while you worked:\n- one\n- two\n  lines"
        );
    }
}
