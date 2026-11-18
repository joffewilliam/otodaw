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

// ------------------------------------------------------------------ the step files on disk

use music_model::commands::{pack_steps, step_text, trim_steps};

/// The names of the files in `dir`, sorted (folders left out).
fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|rd| rd.flatten().filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// Write a packed step back as the plain `<n>.toml` an older version of the app wrote.
fn unpack(f: &Path) {
    let name = f.file_name().unwrap().to_string_lossy().to_string();
    let text = step_text(f).unwrap().unwrap();
    std::fs::write(f.with_file_name(name.strip_suffix(".gz").unwrap()), text).unwrap();
    std::fs::remove_file(f).unwrap();
}

fn whats(t: &T) -> Vec<(String, String)> {
    t.s.undo_list().steps.iter().map(|s| (s.what.clone(), s.who.clone())).collect()
}

#[test]
fn steps_are_packed_and_plain_steps_of_an_older_version_undo_and_redo_the_same() {
    let (mut a, mut b) = (T::new("packed", "user"), T::new("plain", "user"));
    five_changes(&mut a);
    five_changes(&mut b);
    // a new step is a gzip file (the first one says there was no song file)
    let names = files(&a.s.history_dir());
    assert_eq!(names, ["000001.none", "000002.toml.gz", "000003.toml.gz", "000004.toml.gz", "000005.toml.gz"]);
    let packed = std::fs::read(a.s.history_dir().join("000005.toml.gz")).unwrap();
    assert_eq!(packed[..2], [0x1f, 0x8b], "gzip");
    // the history of b as an older version left it: plain files, and one already packed
    for f in b.s.history().iter().filter(|f| !f.ends_with("000003.toml.gz") && !f.ends_with("000001.none")) {
        unpack(f);
    }
    assert_eq!(files(&b.s.history_dir()), ["000001.none", "000002.toml", "000003.toml.gz", "000004.toml", "000005.toml"]);
    assert_eq!(whats(&a), whats(&b));
    assert_eq!(b.s.undo_list().current, 5);
    // every state is reached the same way from both, in any order
    for target in [3, 0, 5, 2, 4, 1, 5] {
        a.goto(target);
        b.goto(target);
        assert_eq!(a.text(), b.text(), "state {target}");
        assert_eq!(whats(&a), whats(&b), "state {target}");
    }
    // a step that came back from the redo list is packed
    b.run("track add strings");
    a.run("track add strings");
    assert_eq!(a.text(), b.text());
    assert!(files(&b.s.history_dir()).iter().all(|n| n.ends_with(".toml.gz") || n.ends_with(".none")), "{:?}", files(&b.s.history_dir()));
}

#[test]
fn plain_steps_are_packed_a_few_at_a_time_and_nothing_changes_for_undo() {
    let (mut a, mut b) = (T::new("packsame", "user"), T::new("packlazy", "user"));
    five_changes(&mut a);
    five_changes(&mut b);
    let hist = b.s.history_dir();
    for f in b.s.history().iter().filter(|f| !f.ends_with("000001.none")) {
        unpack(f);
    }
    assert_eq!(pack_steps(&hist, 3), 3);
    assert_eq!(files(&hist), ["000001.none", "000002.toml.gz", "000003.toml.gz", "000004.toml.gz", "000005.toml"]);
    assert_eq!(whats(&a), whats(&b), "half packed");
    assert_eq!(pack_steps(&hist, 3), 1);
    assert_eq!(pack_steps(&hist, 3), 0);
    assert_eq!(files(&hist), files(&a.s.history_dir()));
    // a folder with no steps, and one that is not there
    assert_eq!(pack_steps(&hist.join("labels"), 3), 0);
    assert_eq!(pack_steps(&hist.join("missing"), 3), 0);
    for target in [0, 5] {
        a.goto(target);
        b.goto(target);
        assert_eq!(a.text(), b.text(), "state {target}");
    }
}

#[test]
fn trimming_keeps_the_newest_steps_with_their_names_and_kept_options() {
    let (mut a, mut b) = (T::new("trimmed", "user"), T::new("whole", "user"));
    for t in [&mut a, &mut b] {
        five_changes(t);
        t.run("track add strings");
        t.run("track add brass");
        t.run("track add choir");
    }
    let hist = a.s.history_dir();
    let before = whats(&a);
    assert_eq!(before.len(), 9, "the start and eight changes");
    // one plain step among the old ones, and options files kept with an old and a new step
    unpack(&hist.join("000003.toml.gz"));
    std::fs::create_dir_all(hist.join("picks")).unwrap();
    std::fs::write(hist.join("picks").join("000002.toml"), "old").unwrap();
    std::fs::write(hist.join("picks").join("000007.toml"), "kept").unwrap();
    // more to keep than there are: nothing goes
    assert_eq!(trim_steps(&hist, 8), 0);
    assert_eq!(trim_steps(&hist, 3), 5);
    assert_eq!(files(&hist), ["000006.toml.gz", "000007.toml.gz", "000008.toml.gz"]);
    assert_eq!(files(&hist.join("labels")), ["000006.txt", "000007.txt", "000008.txt"]);
    assert_eq!(files(&hist.join("picks")), ["000007.toml"]);
    // the list: the oldest state that is left, then the three kept changes under their names
    let l = a.s.undo_list();
    assert_eq!((l.steps.len(), l.current), (4, 3));
    assert_eq!(whats(&a)[1..], before[6..]);
    // undo reaches the same songs as in the history that was not trimmed, and no further
    for back in 1..=3 {
        a.run("undo");
        b.run("undo");
        assert_eq!(a.text(), b.text(), "{back} back");
    }
    let e = a.s.run(&tokenize("undo").unwrap()).unwrap_err();
    assert!(e.to_string().contains("nothing to undo"), "{e}");
    assert_eq!(a.text(), b.text(), "a refused undo changes nothing");
    a.run("redo 3");
    b.run("redo 3");
    assert_eq!(a.text(), b.text());
    assert_eq!(whats(&a)[1..], before[6..]);
}

#[test]
fn a_write_cut_off_loses_no_other_step() {
    let mut t = T::new("torn", "user");
    five_changes(&mut t);
    let hist = t.s.history_dir();
    let (first_list, text) = (whats(&t), t.text());
    // a kill while step 6 was written: only its temp file is there, with part of the bytes
    let whole = std::fs::read(hist.join("000005.toml.gz")).unwrap();
    std::fs::write(hist.join("000006.toml.gz.tmp"), &whole[..whole.len() / 2]).unwrap();
    assert_eq!(t.s.history().len(), 5);
    assert_eq!(whats(&t), first_list);
    // the next change takes that number, and its write replaces the temp file
    t.run("track add strings");
    assert_eq!(files(&hist), ["000001.none", "000002.toml.gz", "000003.toml.gz", "000004.toml.gz", "000005.toml.gz", "000006.toml.gz"]);
    t.run("undo");
    assert_eq!(t.text(), text);
    assert_eq!(files(&hist).len(), 5);
    // the list from here on: the five changes, and the one that waits in the redo list
    let list = whats(&t);
    assert_eq!(list.len(), 7);

    // a kill while step 5 was packed, after the packed file was written: the plain file is still
    // there. The step counts once, and undoing it takes both files.
    let plain = step_text(&hist.join("000005.toml.gz")).unwrap().unwrap();
    std::fs::write(hist.join("000005.toml"), &plain).unwrap();
    assert_eq!(t.s.history().len(), 5);
    assert_eq!(whats(&t), list);
    t.run("undo");
    assert_eq!(files(&hist), ["000001.none", "000002.toml.gz", "000003.toml.gz", "000004.toml.gz"]);
    t.run("redo");
    assert_eq!(t.text(), text);

    // a kill while step 4 was packed, before the packed file was whole: the plain file and a temp
    // file. The plain file is the step, and the next pack finishes the job.
    unpack(&hist.join("000004.toml.gz"));
    std::fs::write(hist.join("000004.toml.gz.tmp"), &whole[..10]).unwrap();
    assert_eq!(t.s.history().len(), 5);
    assert_eq!(pack_steps(&hist, 10), 1);
    assert_eq!(files(&hist), ["000001.none", "000002.toml.gz", "000003.toml.gz", "000004.toml.gz", "000005.toml.gz"]);
    assert_eq!(whats(&t), list);

    // a step file that is damaged (a disk fault, not a cut-off write): undo says so and changes
    // nothing, and the steps after it still undo
    let f = hist.join("000003.toml.gz");
    let bytes = std::fs::read(&f).unwrap();
    std::fs::write(&f, &bytes[..bytes.len() / 2]).unwrap();
    assert!(t.s.run(&tokenize("undo 3").unwrap()).is_err());
    assert_eq!(t.text(), text);
    assert_eq!(t.s.history().len(), 5);
    t.run("undo 2");
    assert_eq!(t.s.history().len(), 3);
}
