//! The sound options panel's view of the song's offers (docs/editor.md part 6): the open offers
//! and the ones picked lately, read from `<song>.options.toml`. The agent writes the file with
//! `offer ... offer end`; the panel plays an option with `Sessions::option_song` and the engine's
//! `audition`, and picks with the `pick` command, the same command path the agent uses.

use music_model::py::PyVal;
use music_model::sidefiles::OptionsFile;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OptionView {
    pub n: i64,
    pub label: String,
    /// No commands: the song as it is.
    pub current: bool,
    pub commands: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OfferView {
    pub name: String,
    pub title: String,
    /// The section name, or `bars 9-16`.
    pub place: String,
    pub first: i64,
    pub last: i64,
    pub by: String,
    /// `open`, `picked` or `none`.
    pub state: String,
    pub picked: i64,
    pub pick_time: String,
    pub options: Vec<OptionView>,
}

/// The options file beside a song file (`<name>.song.toml` -> `<name>.options.toml`).
pub fn options_path(song: &Path) -> PathBuf {
    let file = song.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    let name = file.strip_suffix(".song.toml").or_else(|| file.strip_suffix(".toml")).unwrap_or(&file).to_string();
    song.with_file_name(format!("{name}.options.toml"))
}

fn bar(v: Option<&PyVal>) -> i64 {
    match v {
        Some(PyVal::Int(b)) => *b,
        Some(PyVal::Float(b)) => *b as i64,
        _ => 1,
    }
}

/// The song's offers, in the file's order. No file: none.
pub fn offers(song: &Path) -> Result<Vec<OfferView>, String> {
    let of = OptionsFile::open(&options_path(song))?;
    Ok(of
        .offers
        .iter()
        .map(|o| OfferView {
            name: o.name.clone(),
            title: o.title.clone(),
            place: o.place(),
            first: bar(o.bars.first()),
            last: bar(o.bars.get(1)),
            by: o.by.clone(),
            state: o.state.clone(),
            picked: o.picked,
            pick_time: o.pick_time.clone(),
            options: o
                .options
                .iter()
                .map(|x| OptionView { n: x.n, label: x.label.clone(), current: x.commands.is_empty(), commands: x.commands.clone() })
                .collect(),
        })
        .collect())
}

/// When the options file last changed and its size (None: no file), so the panel reads it again
/// only after a change.
pub fn stamp(song: &Path) -> Option<(u128, u64)> {
    let m = std::fs::metadata(options_path(song)).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some((t, m.len()))
}
