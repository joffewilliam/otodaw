//! The undo history panel (docs/editor.md, "Undo history"): the steps of the open song with the
//! name of each, which one the song is at, and going to a step as one command (`undo n` or
//! `redo n`, run as the user like Edit > Undo). The names and the list are in
//! `music_model::commands` (`undo_list`); this adds where a song's history is and the page's JSON.

use crate::project::Layout;
use crate::session::{Edit, Sessions};
use crate::settings::Settings;
use music_model::commands::{undo_list, UndoList};
use serde_json::{json, Value};
use std::path::Path;

/// The undo history of `song`.
pub fn list(song: &Path, settings: &Settings) -> UndoList {
    undo_list(&Layout::of(song, settings).history)
}

/// The list as the page reads it: `current` and a `steps` array, state 0 first. `agent` is true
/// for a step the agent made (`who` starts with `agent:`).
pub fn to_json(l: &UndoList) -> Value {
    let steps: Vec<Value> = l
        .steps
        .iter()
        .map(|s| json!({ "what": s.what, "who": s.who, "time": s.time, "agent": s.who.starts_with("agent:") }))
        .collect();
    json!({ "current": l.current, "steps": steps })
}

/// Take the song to state `target` of its undo history with one command. Nothing happens when
/// it is there already. The agent sees the move in `changes` like any undo.
pub async fn goto(sessions: &Sessions, song: &Path, settings: &Settings, target: usize) -> Result<Edit, String> {
    let l = list(song, settings);
    match l.line_to(target)? {
        None => Ok(Edit { ok: true, output: vec![] }),
        Some(line) => Ok(sessions.edit(song, &[line]).await),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::{code, slow_sessions, Scratch};
    use crate::session::USER;
    use std::time::Duration;

    /// The editor's settings for the scratch folder.
    fn settings_of(s: &Scratch) -> Settings {
        let f = s.dir.join("settings.toml");
        let p = |x: &Path| format!("\"{}\"", x.display().to_string().replace('\\', "/"));
        std::fs::write(&f, format!("projects = {}\nsong_folders = [{}]\nreports = {}\n", p(&s.dir.join("projects")), p(&s.dir.join("songs")), p(&s.dir.join("reports")))).unwrap();
        Settings::load_from(&f, &code()).unwrap()
    }

    fn go(ss: &Sessions, s: &Scratch, st: &Settings, target: usize) -> Edit {
        let r = tokio::runtime::Runtime::new().unwrap().block_on(goto(ss, &s.song, st, target)).unwrap_or_else(|e| panic!("{e}: {:?}", list(&s.song, st)));
        assert!(r.ok, "{:?}", r.output);
        r
    }

    #[test]
    fn the_list_names_each_step_marks_the_agent_and_follows_the_position() {
        let s = Scratch::new("undo_list", "daw_test_riddim", "undo_list");
        let st = settings_of(&s);
        let ss = slow_sessions(&s, Duration::ZERO);
        assert!(ss.batch(&s.song, USER, "track add hand_a").wait().1);
        assert!(ss.batch(&s.song, "agent:claude", "track add agent_b").wait().1);
        assert!(ss.batch(&s.song, USER, "track add hand_c\ntrack set hand_c vol=-6").wait().1);
        let l = list(&s.song, &st);
        assert_eq!(l.steps.len(), 4, "the start and three steps (a gesture is one step): {l:?}");
        assert_eq!(l.current, 3);
        let j = to_json(&l);
        assert_eq!(j["current"], 3);
        let steps = j["steps"].as_array().unwrap();
        assert_eq!(steps[1]["what"], "track add hand_a");
        assert_eq!((steps[1]["who"].as_str(), steps[1]["agent"].as_bool()), (Some("user"), Some(false)));
        assert_eq!(steps[2]["what"], "track add agent_b");
        assert_eq!((steps[2]["who"].as_str(), steps[2]["agent"].as_bool()), (Some("agent:claude"), Some(true)));
        assert_eq!(steps[3]["what"], "track add hand_c and 1 more");
        assert_eq!(steps[3]["agent"], false);
        // an undo moves the mark and keeps the names
        assert!(ss.batch(&s.song, USER, "undo").wait().1);
        let l = list(&s.song, &st);
        assert_eq!((l.current, l.steps.len()), (2, 4));
        assert_eq!(l.steps[3].what, "track add hand_c and 1 more");
        // an edit by the agent shows up on the next read
        assert!(ss.batch(&s.song, "agent:claude", "track add agent_d").wait().1);
        let l = list(&s.song, &st);
        assert_eq!((l.current, l.steps.len()), (3, 4));
        assert_eq!(l.steps[3].who, "agent:claude");
    }

    #[test]
    fn going_to_a_step_is_one_command_that_reaches_the_same_song_as_stepping() {
        let s = Scratch::new("undo_goto", "daw_test_riddim", "undo_goto");
        let st = settings_of(&s);
        let ss = slow_sessions(&s, Duration::ZERO);
        let mut texts = vec![s.text()];
        for line in ["track add hand_a", "track add hand_b", "track add hand_c", "track add hand_d"] {
            assert!(ss.batch(&s.song, USER, line).wait().1);
            texts.push(s.text());
        }
        assert_eq!(list(&s.song, &st).current, 4);
        // back to step 1 in one command, then forward to 3, then to the start and the end
        let r = go(&ss, &s, &st, 1);
        assert_eq!(s.text(), texts[1]);
        assert_eq!(list(&s.song, &st).current, 1);
        assert!(r.output.iter().any(|l| l.contains("undid 3 change")), "{:?}", r.output);
        go(&ss, &s, &st, 3);
        assert_eq!(s.text(), texts[3]);
        go(&ss, &s, &st, 0);
        assert_eq!(s.text(), texts[0]);
        go(&ss, &s, &st, 4);
        assert_eq!(s.text(), texts[4]);
        // the same step again does nothing, and a step that isn't there is an error
        assert!(go(&ss, &s, &st, 4).output.is_empty());
        assert_eq!(s.text(), texts[4]);
        let err = tokio::runtime::Runtime::new().unwrap().block_on(goto(&ss, &s.song, &st, 9)).unwrap_err();
        assert!(err.contains("no step 9"), "{err}");
        // the go is logged as the user's undo and redo
        let log: Vec<_> = s.log("undo_goto").iter().map(|r| (r[1].clone(), r[3].clone())).collect();
        assert!(log.contains(&("user".to_string(), "undo 3".to_string())) && log.contains(&("user".to_string(), "redo 4".to_string())), "{log:?}");
    }
}
