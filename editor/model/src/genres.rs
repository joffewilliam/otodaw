//! Genre files. Some ship with the editor. For any other genre, the agent researches it and
//! writes its own into the `Genres` folder in the projects folder. A shipped file wins.
use std::path::{Path, PathBuf};

pub const FOLDER: &str = "Genres";

/// Sections `genre show` leaves out: they are for checking and study, not for writing parts.
const NOT_SHOWN: [&str; 3] = ["measured", "references", "sources"];

/// Sections a genre file has to fill in.
const REQUIRED: [&str; 9] = ["drums", "bass", "harmony", "melody", "layers", "arrangement", "mix", "rules", "sources"];

/// Lower-case letters, digits and `_`, so an id can't leave the genre folders.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The file for `id`: the shipped one if there is one, else the one in `own`.
pub fn file_in(built_in: &Path, own: &Path, id: &str) -> PathBuf {
    let shipped = built_in.join(format!("{id}.toml"));
    let mine = own.join(format!("{id}.toml"));
    if !shipped.is_file() && mine.is_file() {
        mine
    } else {
        shipped
    }
}

/// `file_in` for code that has no settings of its own (rendering and measuring).
pub fn file(built_in: &Path, id: &str) -> PathBuf {
    match crate::settings::load(None) {
        Ok(s) => file_in(built_in, &s.projects.join(FOLDER), id),
        Err(_) => built_in.join(format!("{id}.toml")),
    }
}

/// The genre ids in `folders`, sorted, each once.
pub fn names(folders: &[&Path]) -> Vec<String> {
    let mut v: Vec<String> = folders
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()))
        .collect();
    v.sort();
    v.dedup();
    v
}

fn number(v: Option<&toml::Value>) -> Option<f64> {
    v.and_then(|x| x.as_float().or_else(|| x.as_integer().map(|i| i as f64)))
}

/// What's missing from a genre file before the editor can use it. Empty means it's fine.
pub fn problems(text: &str, id: &str) -> Vec<String> {
    let g: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => return vec![format!("not valid TOML: {e}")],
    };
    let mut out = vec![];
    if g.get("meta").and_then(|m| m.get("id")).and_then(|v| v.as_str()) != Some(id) {
        out.push(format!("[meta] id must be \"{id}\""));
    }
    let bpm = g.get("tempo").and_then(|t| t.get("bpm"));
    let part = |k: &str| number(bpm.and_then(|b| b.get(k)));
    match (part("min"), part("common"), part("max")) {
        (Some(a), Some(c), Some(b)) if a > 0.0 && a <= c && c <= b => {}
        _ => out.push("[tempo] bpm needs min, common and max, in that order and above 0".into()),
    }
    let lufs = number(g.get("mix").and_then(|m| m.get("loudness_lufs")).and_then(|l| l.get("common")));
    if !lufs.is_some_and(|l| l < 0.0) {
        out.push("[mix] loudness_lufs needs a common value below 0".into());
    }
    for name in REQUIRED {
        if g.get(name).and_then(|s| s.as_table()).is_none_or(|t| t.is_empty()) {
            out.push(format!("[{name}] is missing or empty"));
        }
    }
    let sources = g.get("sources").and_then(|s| s.get("list")).and_then(|l| l.as_array());
    if sources.is_none_or(|l| l.is_empty()) {
        out.push("[sources] list must name where the facts came from".into());
    }
    out
}

/// A genre file without the sections in `NOT_SHOWN`.
pub fn show(text: &str) -> String {
    let mut shown = true;
    let mut out = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest.trim_start_matches('[');
            if let Some(end) = name.find(']') {
                let head = &name[..end];
                if head.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
                    let root = head.split('.').next().unwrap_or_default();
                    shown = !NOT_SHOWN.contains(&root);
                }
            }
        }
        if shown {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[meta]
id = "dubstep"
[tempo]
bpm = { min = 138, max = 145, common = 140 }
[drums]
a = 1
[bass]
a = 1
[harmony]
a = 1
[melody]
a = 1
[layers]
a = 1
[arrangement]
a = 1
[mix]
loudness_lufs = { min = -10, max = -6, common = -8 }
[rules]
a = 1
[measured]
tracks = []
[sources]
list = [ { title = "x", url = "https://example.com", used_for = "tempo" } ]
"#;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("genres_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("built")).unwrap();
        std::fs::create_dir_all(d.join("own")).unwrap();
        d
    }

    #[test]
    fn ids_cant_leave_the_folder() {
        assert!(valid_id("deep_house") && valid_id("dnb2"));
        for bad in ["", "../x", "a/b", "a\\b", "Dubstep", "a.b"] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn a_shipped_genre_wins_and_a_missing_one_comes_from_the_users_folder() {
        let d = scratch("find");
        let (b, o) = (d.join("built"), d.join("own"));
        std::fs::write(b.join("riddim.toml"), "x").unwrap();
        std::fs::write(o.join("riddim.toml"), "x").unwrap();
        std::fs::write(o.join("dubstep.toml"), "x").unwrap();
        assert_eq!(file_in(&b, &o, "riddim"), b.join("riddim.toml"));
        assert_eq!(file_in(&b, &o, "dubstep"), o.join("dubstep.toml"));
        assert!(!file_in(&b, &o, "polka").exists());
        assert_eq!(names(&[&b, &o]), ["dubstep", "riddim"]);
    }

    #[test]
    fn a_complete_file_has_no_problems() {
        assert_eq!(problems(GOOD, "dubstep"), Vec::<String>::new());
    }

    #[test]
    fn an_unfilled_template_is_refused() {
        let text = GOOD.replace("common = 140", "common = 0").replace("common = -8", "common = 0").replace("list = [ { title = \"x\", url = \"https://example.com\", used_for = \"tempo\" } ]", "list = [ ]");
        let p = problems(&text, "dubstep");
        assert!(p.iter().any(|l| l.contains("bpm")), "{p:?}");
        assert!(p.iter().any(|l| l.contains("loudness_lufs")), "{p:?}");
        assert!(p.iter().any(|l| l.contains("sources")), "{p:?}");
        assert!(problems(GOOD, "riddim").iter().any(|l| l.contains("id")));
        assert!(problems(&GOOD.replace("[rules]\na = 1\n", ""), "dubstep").iter().any(|l| l.contains("[rules]")));
        assert_eq!(problems("not toml [", "dubstep").len(), 1);
    }

    #[test]
    fn show_leaves_out_the_study_sections() {
        let s = show("[tempo]\nbpm = 1\n[measured]\nx = 1\n[measured.y]\nz = 2\n[[references.a]]\nb = 1\n[rules]\nr = 1\n[sources]\nlist = []\n");
        assert_eq!(s, "[tempo]\nbpm = 1\n[rules]\nr = 1\n");
    }

    #[test]
    fn every_shipped_genre_passes_the_same_check() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/music_research/genres");
        for id in names(&[&d]) {
            let text = std::fs::read_to_string(d.join(format!("{id}.toml"))).unwrap();
            assert_eq!(problems(&text, &id), Vec::<String>::new(), "{id}");
        }
    }
}
