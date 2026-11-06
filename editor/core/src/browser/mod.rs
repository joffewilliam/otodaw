//! The browser (docs/app_shell.md, "Browser"): the sample index and its search (`library`), the
//! tree of packs, folders, types and tags (`tree`), and the preview player (`preview`).
//! No UI here; `src-tauri/src/browser.rs` turns it into commands for the panel.

pub mod library;
pub mod preview;
pub mod tree;

use library::{find_command_in, Library, Scope};
use serde::Serialize;

/// One line of the result list.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub pack: String,
    pub kind: String,
    #[serde(rename = "type")]
    pub ty: String,
    /// `F#m`, or empty.
    pub key: String,
    pub bpm: Option<f64>,
    /// Seconds; None for a catalogue instrument.
    pub length: Option<f64>,
    /// Semitones to the asked key, when a key was asked for.
    pub tune: Option<i32>,
    /// What a catalogue instrument is for.
    pub note: String,
    /// The sound file; empty for a catalogue instrument.
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SearchResult {
    /// All samples that fit.
    pub total: usize,
    pub rows: Vec<Row>,
    /// The key the search used (empty: any key).
    pub key: String,
    /// The key found nothing, so the rows are in other keys.
    pub other_keys: bool,
}

/// Run the search box's text: the `find` syntax plus plain words. `song_key` is the song's key
/// when "In key" is on (None: any key). `limit` rows are returned, `total` counts all.
pub fn search(lib: &Library, text: &str, scope: Option<&str>, song_key: Option<&str>, limit: usize) -> Result<SearchResult, String> {
    let args: Vec<String> = text.split_whitespace().map(String::from).collect();
    let scope = Scope { id_prefix: scope.filter(|s| !s.is_empty()).map(String::from), restricted: true };
    let r = find_command_in(lib, &args, song_key, 0, &scope)?;
    let rows = r
        .hits
        .iter()
        .take(limit)
        .map(|h| {
            let rec = lib.record(h);
            Row {
                id: rec.id.clone(),
                name: rec.name.clone(),
                pack: rec.pack.clone(),
                kind: rec.kind.clone(),
                ty: rec.ty.clone().unwrap_or_default(),
                key: rec.key.clone().unwrap_or_default(),
                bpm: rec.bpm,
                length: rec.length_s,
                tune: h.tune,
                note: if rec.is_instrument() { rec.use_.clone().unwrap_or_default() } else { String::new() },
                path: rec.path.clone().unwrap_or_default(),
            }
        })
        .collect();
    Ok(SearchResult { total: r.hits.len(), rows, key: r.key.unwrap_or_default(), other_keys: r.dropped })
}
