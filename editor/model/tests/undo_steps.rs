//! The undo history list (docs/model.md, "Undo steps"): the name and author of each step, the
//! current position, names that stay with a change through undo and redo, a group of changes as
//! one named step, and going to a step with one command reaching the same song as stepping there
//! one step at a time. Covers src/commands/steps.rs.

use music_model::commands::{tokenize, Env, Session};
use music_model::seams::Backends;
use music_model::settings::{self, Settings};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct T {
    dir: PathBuf,
    path: PathBuf,
    env: Rc<Env>,
    s: Session,
}

fn code() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

impl T {
    fn new(name: &str, who: &str) -> T {
        let dir = std::env::temp_dir().join(format!("daw_rs_undo_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let st = Settings {
            tools: dir.join("tools"),
            projects: dir.join("projects"),
            sample_folders: vec![],
            instrument_folders: vec![],
            plugin_folders: vec![],
            song_folders: vec![dir.clone()],
            reports: dir.join("reports"),
            mcp_port: settings::MCP_PORT,
            file: None,
            code: code(),
        };
        let mut env = Env::new(st);
        env.cache = dir.join("cache");
        let path = dir.join("t.song.toml");
        let env = Rc::new(env);
        let s = Session::new(&path, Some(who), env.clone(), Rc::new(RefCell::new(Backends::none()))).unwrap();
        T { dir, path, env, s }
    }
    fn as_who(&mut self, who: &str) {
        self.s = Session::new(&self.path, Some(who), self.env.clone(), Rc::new(RefCell::new(Backends::none()))).unwrap();
    }
    fn run(&mut self, line: &str) {
        let toks = tokenize(line).unwrap();
        self.s.run(&toks).unwrap_or_else(|e| panic!("'{line}' failed: {e}"));
    }
    fn text(&self) -> Option<String> {
        std::fs::read_to_string(&self.path).ok()
    }
    /// Run the one command that takes the song to state `target`.
    fn goto(&mut self, target: usize) {
        let l = self.s.undo_list();
        if let Some(line) = l.line_to(target).unwrap() {
            self.run(&line);
        }
        assert_eq!(self.s.undo_list().current, target, "the position after going to step {target}");
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn five_changes(t: &mut T) {
    t.run("new key=\"C minor\" bpm=120 bars=8");
    t.run("track add lead");
    t.run("track add pad");
    t.run("track add bass");
    t.run("track add keys");
}

#[test]
fn each_step_has_a_name_an_author_and_the_position_is_the_newest() {
    let mut t = T::new("labels", "user");
    five_changes(&mut t);
    let l = t.s.undo_list();
    assert_eq!(l.steps.len(), 6, "the start and five changes");
    assert_eq!(l.current, 5);
    assert_eq!(l.steps[0].what, "");
    assert!(l.steps[1].what.starts_with("new "), "{:?}", l.steps[1]);
    assert_eq!(l.steps[2].what, "track add lead");
    assert_eq!(l.steps[5].what, "track add keys");
    assert!(l.steps[1..].iter().all(|s| s.who == "user" && !s.time.is_empty()), "{:?}", l.steps);
}

#[test]
fn a_step_made_by_the_agent_says_so() {
    let mut t = T::new("agent", "user");
    five_changes(&mut t);
    t.as_who("agent:claude");
    t.run("track add strings");
    let l = t.s.undo_list();
    assert_eq!(l.steps.last().unwrap().who, "agent:claude");
    assert_eq!(l.steps.last().unwrap().what, "track add strings");
    assert_eq!(l.steps[5].who, "user", "the user's step keeps its author");
}

#[test]
fn undo_and_redo_move_the_position_and_the_names_stay_with_the_changes() {
    let mut t = T::new("moves", "user");
    five_changes(&mut t);
    let names: Vec<String> = t.s.undo_list().steps.iter().map(|s| s.what.clone()).collect();
    t.run("undo 2");
    let l = t.s.undo_list();
    assert_eq!(l.current, 3);
    assert_eq!(l.steps.len(), 6, "the undone steps stay in the list to redo");
    assert_eq!(l.steps.iter().map(|s| s.what.clone()).collect::<Vec<_>>(), names);
    t.run("redo 1");
    assert_eq!(t.s.undo_list().current, 4);
    t.run("redo 1");
    assert_eq!(t.s.undo_list().current, 5);
    assert_eq!(t.s.undo_list().steps.iter().map(|s| s.what.clone()).collect::<Vec<_>>(), names);
}

#[test]
fn a_new_change_after_an_undo_drops_the_steps_it_replaces() {
    let mut t = T::new("branch", "user");
    five_changes(&mut t);
    t.run("undo 2");
    t.run("track add drums");
    let l = t.s.undo_list();
    assert_eq!(l.current, l.steps.len() - 1, "nothing to redo");
    assert_eq!(l.steps.len(), 5);
    assert_eq!(l.steps.last().unwrap().what, "track add drums");
    assert!(l.steps.iter().all(|s| s.what != "track add bass" && s.what != "track add keys"));
}

#[test]
fn a_group_of_changes_is_one_step_named_after_the_first() {
    let mut t = T::new("group", "user");
    t.run("new key=\"C minor\" bpm=120 bars=8");
    let mark = t.s.history_mark();
    t.run("track add lead");
    t.run("track add pad");
    t.run("track add bass");
    assert_eq!(t.s.merge_history_since(mark).unwrap(), 3);
    let l = t.s.undo_list();
    assert_eq!(l.steps.len(), 3, "the start, the new song, and the group");
    assert_eq!(l.steps[2].what, "track add lead and 2 more");
    t.run("undo 1");
    assert!(!t.text().unwrap().contains("lead"), "one undo takes back the whole group");
}

#[test]
fn a_step_without_a_name_shows_as_a_change() {
    let mut t = T::new("plain", "user");
    five_changes(&mut t);
    let hist = t.s.history_dir();
    std::fs::remove_dir_all(hist.join("labels")).unwrap();
    let l = t.s.undo_list();
    assert_eq!(l.steps.len(), 6);
    assert!(l.steps[1..].iter().all(|s| s.what == "A change" && s.who.is_empty()), "{:?}", l.steps);
    assert_eq!(l.current, 5);
}

#[test]
fn going_to_a_step_reaches_the_song_that_stepping_there_one_at_a_time_reaches() {
    let mut t = T::new("goto", "user");
    five_changes(&mut t);
    // the song at every state, taken by stepping one at a time
    let mut texts: Vec<Option<String>> = vec![t.text()];
    for _ in 0..5 {
        t.run("undo 1");
        texts.push(t.text());
    }
    texts.reverse();
    assert!(texts[0].is_none(), "before the first change there is no song file");
    for i in 1..texts.len() {
        assert_ne!(texts[i], texts[i - 1], "state {i} differs from the one before");
    }
    for from in 0..=5 {
        for to in 0..=5 {
            // one command
            t.goto(from);
            assert_eq!(t.text(), texts[from], "state {from}");
            t.goto(to);
            assert_eq!(t.text(), texts[to], "from state {from} to {to} in one command");
            // one step at a time
            t.goto(from);
            while t.s.undo_list().current != to {
                let cur = t.s.undo_list().current;
                t.run(if cur > to { "undo 1" } else { "redo 1" });
            }
            assert_eq!(t.text(), texts[to], "from state {from} to {to} one step at a time");
        }
    }
    let l = t.s.undo_list();
    assert!(l.line_to(l.steps.len()).is_err(), "a step past the end is an error");
    assert_eq!(l.line_to(l.current).unwrap(), None, "going to the current step does nothing");
}

#[test]
fn going_to_a_step_is_one_undo_step_for_the_agent_to_see() {
    let mut t = T::new("one", "user");
    five_changes(&mut t);
    assert_eq!(t.s.undo_list().line_to(1).unwrap(), Some("undo 4".to_string()));
    t.goto(1);
    assert_eq!(t.s.undo_list().line_to(4).unwrap(), Some("redo 3".to_string()));
}
