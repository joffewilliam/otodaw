//! The browser (docs/app_shell.md, "Browser"): the sample index and its search (`library`), the
//! tree of packs, folders, types and tags (`tree`), and the preview player (`preview`).
//! No UI here; `src-tauri/src/browser.rs` turns it into commands for the panel.

pub mod library;
pub mod preview;
pub mod tree;

use library::{find_command_in, Library, Scope};
use music_model::userlib::UserLib;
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
    /// The user starred it.
    pub fav: bool,
    /// The user's own tags.
    pub tags: Vec<String>,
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

/// Run the search box's text: the `find` syntax plus plain words, and `tag=<word>` for samples that
/// have the word as one of the user's tags or the library's. `starred` keeps only the samples the
/// user starred. `song_key` is the song's key when "In key" is on (None: any key). `limit` rows are
/// returned, `total` counts all.
pub fn search(lib: &Library, text: &str, scope: Option<&str>, song_key: Option<&str>, limit: usize, user: &UserLib, starred: bool) -> Result<SearchResult, String> {
    let mut args: Vec<String> = vec![];
    let mut tags: Vec<String> = vec![];
    for w in text.split_whitespace() {
        match w.strip_prefix("tag=") {
            Some(t) => tags.push(music_model::userlib::clean_tag(t)?),
            None => args.push(w.to_string()),
        }
    }
    let scope = Scope { id_prefix: scope.filter(|s| !s.is_empty()).map(String::from), restricted: true, ..Default::default() };
    let mut r = find_command_in(lib, &args, song_key, 0, &scope)?;
    // The `find` command leaves out a word that fits no sample and says so. The list has no place
    // to say it, so here a word that fits nothing finds nothing.
    if !r.unused.is_empty() {
        r.hits.clear();
    }
    if starred || !tags.is_empty() {
        r.hits.retain(|h| {
            let rec = lib.record(h);
            (!starred || user.is_favourite(&rec.id)) && tags.iter().all(|t| user.has_tag(&rec.id, t) || rec.tags.iter().any(|x| x == t))
        });
    }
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
                fav: user.is_favourite(&rec.id),
                tags: user.tags_of(&rec.id).to_vec(),
            }
        })
        .collect();
    Ok(SearchResult { total: r.hits.len(), rows, key: r.key.unwrap_or_default(), other_keys: r.dropped })
}

#[cfg(test)]
mod tests {
    use super::*;
    use library::Record;

    fn rec(id: &str, tags: &[&str]) -> Record {
        Record {
            id: id.into(),
            name: id.rsplit('/').next().unwrap().into(),
            pack: id.split('/').next().unwrap().into(),
            kind: "one_shot".into(),
            ty: Some("kick".into()),
            path: Some(format!("D:/x/{id}.wav")),
            tags: tags.iter().map(|s| s.to_string()).collect(),
            ai_ok: true,
            ..Default::default()
        }
    }

    #[test]
    fn stars_and_user_tags_filter_the_search() {
        let lib = Library::new(vec![rec("p/a", &["dark"]), rec("p/b", &[]), rec("q/c", &[])], String::new());
        let mut u = UserLib::default();
        u.set_favourite("p/b", true);
        u.set_favourite("q/c", true);
        u.add_tag("p/b", "mine");
        u.add_tag("q/c", "mine");
        let ids = |r: SearchResult| r.rows.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
        let all = search(&lib, "", None, None, 10, &u, false).unwrap();
        assert_eq!(all.total, 3);
        assert!(all.rows.iter().any(|r| r.id == "p/b" && r.fav && r.tags == ["mine"]));
        assert!(all.rows.iter().any(|r| r.id == "p/a" && !r.fav && r.tags.is_empty()));
        let stars = search(&lib, "", None, None, 10, &u, true).unwrap();
        // the three fit equally, so the packs take turns (p/a, q/c, p/b) and the stars keep that order
        assert_eq!((stars.total, ids(stars)), (2, vec!["q/c".to_string(), "p/b".to_string()]));
        // the total counts every match, the rows stop at the limit
        let one = search(&lib, "", None, None, 1, &u, true).unwrap();
        assert_eq!((one.total, one.rows.len()), (2, 1));
        // tag= reads the user's tags and the library's, with the scope and the other words
        assert_eq!(ids(search(&lib, "tag=mine", None, None, 10, &u, false).unwrap()), ["q/c", "p/b"]);
        assert_eq!(ids(search(&lib, "tag=MINE", Some("q/"), None, 10, &u, false).unwrap()), ["q/c"]);
        assert_eq!(ids(search(&lib, "tag=dark", None, None, 10, &u, false).unwrap()), ["p/a"]);
        assert_eq!(search(&lib, "tag=mine tag=dark", None, None, 10, &u, false).unwrap().total, 0);
        assert!(search(&lib, "tag=a=b", None, None, 10, &u, false).is_err());
        // a rescan that drops a sample leaves the others starred
        let lib2 = Library::new(vec![rec("p/b", &[])], String::new());
        assert_eq!(ids(search(&lib2, "", None, None, 10, &u, true).unwrap()), ["p/b"]);
    }

    #[test]
    fn a_word_that_fits_no_sample_finds_nothing() {
        let lib = Library::new(vec![rec("p/a", &["dark"]), rec("p/b", &[])], String::new());
        let u = UserLib::default();
        let total = |text: &str| search(&lib, text, None, None, 10, &u, false).unwrap().total;
        assert_eq!(total("kick"), 2);
        assert_eq!(total("kick dark"), 1);
        // the `find` command would list both kicks and name the word; the list shows none
        assert_eq!(total("kick glassy"), 0);
        assert_eq!(total("glassy"), 0);
    }
}
