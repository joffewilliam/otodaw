//! Names for the undo steps, and the list the undo history panel shows.
//!
//! Each snapshot in `.history` (and each file in `.history/redo`) can have a name: one line in
//! `labels/<number>.txt` beside it holding `who <tab> time <tab> what`. The folder has no dot in
//! its name, so the step listing and the Python twin (`glob("*.*")`) don't see it. A step with
//! no name (made by the Python twin, or before names existed) shows as "A change".
//!
//! A name belongs to the change, not the file: undo moves it to the redo list and redo moves it
//! back (`move_label`).

use super::*;

/// Who made a change, when, and its command line.
#[derive(Clone, Debug, PartialEq)]
pub struct StepLabel {
    pub who: String,
    pub time: String,
    pub what: String,
}

pub(crate) fn labels_dir(d: &Path) -> PathBuf {
    d.join("labels")
}

fn label_file(step: &Path) -> PathBuf {
    let stem = step.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    labels_dir(step.parent().unwrap_or(Path::new("."))).join(format!("{stem}.txt"))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Name step `step` (a file of a history or redo folder). A failure to write is not an error:
/// the step then shows without a name.
pub(crate) fn write_label(step: &Path, l: &StepLabel) {
    let f = label_file(step);
    if let Some(d) = f.parent() {
        if std::fs::create_dir_all(d).is_err() {
            return;
        }
    }
    let _ = std::fs::write(&f, format!("{}\t{}\t{}", one_line(&l.who), one_line(&l.time), one_line(&l.what)));
}

pub(crate) fn read_label(step: &Path) -> Option<StepLabel> {
    let t = std::fs::read_to_string(label_file(step)).ok()?;
    let mut p = t.splitn(3, '\t');
    Some(StepLabel { who: p.next()?.to_string(), time: p.next()?.to_string(), what: p.next()?.to_string() })
}

/// The name of `from` goes to `to` (another step file), and `from` has none any more.
pub(crate) fn move_label(from: &Path, to: &Path) {
    if let Some(l) = read_label(from) {
        write_label(to, &l);
    }
    let _ = std::fs::remove_file(label_file(from));
}

/// Remove the names of steps that are gone from `dir`.
pub(crate) fn prune_labels(dir: &Path) {
    let ld = labels_dir(dir);
    if !ld.is_dir() {
        return;
    }
    let steps: BTreeSet<String> = dotted(dir).iter().filter_map(|f| f.file_stem().map(|s| s.to_string_lossy().to_string())).collect();
    for f in std::fs::read_dir(&ld).into_iter().flatten().flatten() {
        let p = f.path();
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if !steps.contains(&stem) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// One entry of the undo history. Entry 0 is the oldest song state still kept, with no change
/// before it; entry `i` is the change that made state `i`.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoStep {
    /// The change's command line, "" for entry 0, "A change" when it has no name.
    pub what: String,
    /// `user` or `agent:<name>`; "" when not known.
    pub who: String,
    pub time: String,
}

/// The undo history of a song as the undo panel shows it: every state the song can go to, and
/// which one it is in.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoList {
    pub steps: Vec<UndoStep>,
    /// The song's state: how many of the changes are done (`steps[current]` made it).
    pub current: usize,
}

fn step_of(f: &Path) -> UndoStep {
    match read_label(f) {
        Some(l) => UndoStep { what: l.what, who: l.who, time: l.time },
        None => UndoStep { what: "A change".into(), who: String::new(), time: String::new() },
    }
}

/// The undo history in `history` (a song's `.history` folder): the changes that can be undone,
/// oldest first, then the ones that can be redone, the next one first.
pub fn undo_list(history: &Path) -> UndoList {
    let done = dotted(history);
    let redo = dotted(&history.join("redo"));
    let mut steps = vec![UndoStep { what: String::new(), who: String::new(), time: String::new() }];
    steps.extend(done.iter().map(|f| step_of(f)));
    // the redo files are numbered in the order they were undone: the last one is the next redo
    steps.extend(redo.iter().rev().map(|f| step_of(f)));
    UndoList { steps, current: done.len() }
}

impl UndoList {
    /// The one command that takes the song from its state to state `target`: `undo n` or
    /// `redo n`. None when it is there already.
    pub fn line_to(&self, target: usize) -> Result<Option<String>, String> {
        if target >= self.steps.len() {
            return Err(format!("There is no step {target} in the history."));
        }
        Ok(match target.cmp(&self.current) {
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Less => Some(format!("undo {}", self.current - target)),
            std::cmp::Ordering::Greater => Some(format!("redo {}", target - self.current)),
        })
    }
}

impl Session {
    /// Make the snapshot for a change and name it with the change's command line.
    pub(crate) fn snapshot_as(&self, text: Option<&str>, what: &str) -> CR<()> {
        self.snapshot(text)?;
        if let Some(f) = self.history().last() {
            write_label(f, &StepLabel { who: self.who.clone(), time: changes::now(), what: what.to_string() });
        }
        Ok(())
    }

    /// This song's undo history (see `undo_list`).
    pub fn undo_list(&self) -> UndoList {
        undo_list(&self.history_dir())
    }
}
