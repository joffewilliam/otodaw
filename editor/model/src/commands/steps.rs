//! Names for the undo steps, and the list the undo history panel shows.
//!
//! Each snapshot in `.history` (and each file in `.history/redo`) can have a name: one line in
//! `labels/<number>.txt` beside it holding `who <tab> time <tab> what`. The folder has no dot in
//! its name, so the step listing and the Python twin (`glob("*.*")`) don't see it. A step with
//! no name (made by the Python twin, or before names existed) shows as "A change".
//!
//! A name belongs to the change, not the file: undo moves it to the redo list and redo moves it
//! back (`move_label`).
//!
//! The step files. A step is the whole song text as it was before a change, gzip-packed:
//! `000123.toml.gz` (`000123.none`: there was no song file). Each step is its own file, written
//! whole through a temp file (`durable`), so a kill mid-write loses that one step and no other.
//! Steps written before packing existed are plain `000123.toml`; they read as before, and
//! `pack_steps` packs them a few at a time. `trim_steps` keeps the newest steps when a project
//! opens or closes (docs/app_shell.md, "Working files").

use super::*;
use std::io::{Read, Write};

/// The ending of a packed step file.
pub(crate) const PACKED: &str = "toml.gz";

/// A step file's number as text: its name up to the first dot (`000123` of `000123.toml.gz`).
pub(crate) fn step_stem(f: &Path) -> String {
    let n = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    n.split('.').next().unwrap_or("").to_string()
}

pub(crate) fn is_packed(f: &Path) -> bool {
    f.file_name().is_some_and(|n| n.to_string_lossy().ends_with(".toml.gz"))
}

/// Where the packed file of a step is (the file itself when it is packed).
pub(crate) fn packed_name(f: &Path) -> PathBuf {
    f.with_file_name(format!("{}.{PACKED}", step_stem(f)))
}

/// Remove a step's file. A step whose packing was cut off has a plain file too: it goes as well,
/// or the step would come back.
pub(crate) fn remove_step(f: &Path) -> std::io::Result<()> {
    std::fs::remove_file(f)?;
    let plain = f.with_file_name(format!("{}.toml", step_stem(f)));
    if is_packed(f) && plain.exists() {
        std::fs::remove_file(plain)?;
    }
    Ok(())
}

/// Song text as a step file holds it.
pub(crate) fn pack(text: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::with_capacity(text.len() / 8 + 64), flate2::Compression::new(6));
    // writing to a Vec does not fail
    let _ = e.write_all(text);
    e.finish().unwrap_or_default()
}

/// The song text a step file holds, packed or plain; None for a `.none` step (no song file).
pub fn step_text(f: &Path) -> std::io::Result<Option<String>> {
    if f.extension().is_some_and(|e| e == "none") {
        return Ok(None);
    }
    if !is_packed(f) {
        return py::read_text(f).map(Some);
    }
    let mut t = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(f)?).read_to_string(&mut t)?;
    Ok(Some(if t.contains('\r') { t.replace("\r\n", "\n").replace('\r', "\n") } else { t }))
}

/// The step files of a history folder (or its `redo` folder), oldest first, each step once.
pub fn step_files(dir: &Path) -> Vec<PathBuf> {
    dotted(dir).into_iter().filter(|p| p.is_file()).collect()
}

/// Pack plain steps of `dir` (a history folder or its `redo` folder), at most `most` of them:
/// the packed file is written whole, then the plain one goes. -> how many plain files it dealt
/// with (0: none are left, or none could be packed). A step that can't be read or written stays
/// as it is.
pub fn pack_steps(dir: &Path, most: usize) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut plain: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "toml") && !step_stem(p).is_empty()).collect();
    plain.sort();
    let mut done = 0;
    for f in plain.into_iter().take(most) {
        let to = packed_name(&f);
        if !to.exists() {
            let Ok(bytes) = std::fs::read(&f) else { continue };
            if crate::durable::write_beside(&to, &pack(&bytes)).is_err() {
                continue;
            }
        }
        if std::fs::remove_file(&f).is_ok() {
            done += 1;
        }
    }
    done
}

/// Keep the newest `keep` steps of `history` (a song's `.history` folder) and remove the older
/// ones, with their names and kept options files. The redo list stays. -> how many steps went.
pub fn trim_steps(history: &Path, keep: usize) -> usize {
    let all = dotted(history);
    if all.len() <= keep {
        return 0;
    }
    let mut gone = 0;
    for old in &all[..all.len() - keep] {
        if remove_step(old).is_ok() {
            gone += 1;
        }
    }
    prune_labels(history);
    let left: BTreeSet<String> = dotted(history).iter().map(|f| step_stem(f)).collect();
    for f in dotted(&picks_dir(history)) {
        if !left.contains(&step_stem(&f)) {
            let _ = std::fs::remove_file(f);
        }
    }
    gone
}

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
    let stem = step_stem(step);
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
    let steps: BTreeSet<String> = dotted(dir).iter().map(|f| step_stem(f)).collect();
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
