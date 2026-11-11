//! The command guide for the agent (docs/guide): a small index, and one file per topic. The
//! `guide` tool gives the index, or one topic by name. Each file is built into the program; the
//! code folder's copy is read first, so the guide stays current while the tools change. The
//! word bank parts are hidden where the word bank is off (`word_bank::visible_guide`).

use crate::settings::Settings;

/// The longest index the `guide` tool may give, in characters.
pub const INDEX_LIMIT: usize = 4000;
/// The longest topic file, in characters.
pub const TOPIC_LIMIT: usize = 9000;

const INDEX: &str = include_str!("../../../../docs/guide/index.md");

macro_rules! topics {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_str!(concat!("../../../../docs/guide/", $name, ".md")))),+]
    };
}

/// The topics as built, in the index's order.
const TOPICS: &[(&str, &str)] = topics![
    "running",
    "song",
    "composing",
    "genres",
    "riddim",
    "tracks",
    "instruments",
    "layers",
    "samples",
    "slices",
    "clips",
    "audio_clips",
    "notes",
    "roll",
    "patterns",
    "named_patterns",
    "effects",
    "effect_types",
    "automation",
    "render",
    "levels",
    "key",
    "done",
    "vocals",
    "word_bank",
    "user",
    "projects",
];

fn folder(s: &Settings) -> std::path::PathBuf {
    s.code.join("docs").join("guide")
}

/// A topic name is lower-case letters, digits and `_`, so it can't name a file outside the folder.
fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// One file as these settings may show it: the code folder's copy, else the built one. None when
/// there is no such file, or nothing of it is left to show.
fn read(s: &Settings, name: &str, built: Option<&str>) -> Option<String> {
    let text = std::fs::read_to_string(folder(s).join(format!("{name}.md"))).ok().or_else(|| built.map(str::to_string))?;
    let text = crate::word_bank::visible_guide(s, text);
    (!text.trim().is_empty()).then_some(text)
}

fn built(name: &str) -> Option<&'static str> {
    TOPICS.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// The index: how commands are run, the order of work and the list of topics.
pub fn index(s: &Settings) -> String {
    read(s, "index", Some(INDEX)).unwrap_or_default()
}

/// The topics these settings can show: the built ones in the index's order, then any other file
/// in the code folder's `docs/guide`.
pub fn topics(s: &Settings) -> Vec<String> {
    let mut names: Vec<String> = TOPICS.iter().map(|(n, _)| n.to_string()).collect();
    let mut more: Vec<String> = std::fs::read_dir(folder(s))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_string();
            (p.extension().and_then(|x| x.to_str()) == Some("md") && is_name(&stem) && stem != "index" && !names.contains(&stem)).then_some(stem)
        })
        .collect();
    more.sort();
    names.extend(more);
    names.retain(|n| read(s, n, built(n)).is_some());
    names
}

/// One topic's text, or an error that lists the topic names.
pub fn topic(s: &Settings, name: &str) -> Result<String, String> {
    let name = name.trim().trim_end_matches(".md").to_ascii_lowercase().replace([' ', '-'], "_");
    if name == "index" {
        return Ok(index(s));
    }
    is_name(&name)
        .then(|| read(s, &name, built(&name)))
        .flatten()
        .ok_or_else(|| format!("No guide topic '{name}'. The topics are: {}.", topics(s).join(", ")))
}

/// The topic names an index's list names: its lines that start with "- `name`:".
pub fn listed(index: &str) -> Vec<String> {
    index.lines().filter_map(|l| l.strip_prefix("- `")?.split_once("`:").map(|(n, _)| n.to_string())).filter(|n| is_name(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Settings with an empty code folder (so the built files are read) and the word bank on or off.
    fn settings(tag: &str, word_bank: bool) -> (Settings, PathBuf) {
        let d = std::env::temp_dir().join(format!("guide_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if word_bank {
            std::fs::create_dir_all(d.join("word_bank_venv")).unwrap();
        }
        let mut s = Settings::load_from(&d.join("none.toml"), &d).unwrap();
        s.tools = d.clone();
        (s, d)
    }

    #[test]
    fn the_index_is_small_and_names_every_topic() {
        for on in [false, true] {
            let (s, d) = settings(if on { "index_on" } else { "index_off" }, on);
            let i = index(&s);
            assert!(i.starts_with("# Song agent guide"), "{}", &i[..40.min(i.len())]);
            assert!(i.chars().count() <= INDEX_LIMIT, "the index has {} characters", i.chars().count());
            for part in ["## Run commands", "## Order of work", "## Topics", "`help <command>` prints the usage, options and examples", "`help` lists all commands"] {
                assert!(i.contains(part), "the index lacks {part}");
            }
            // the index lists exactly the topics there are, and each one has text
            assert_eq!(listed(&i), topics(&s));
            for name in listed(&i) {
                let t = topic(&s, &name).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert!(t.trim_start().trim_start_matches("<!-- word-bank -->").trim_start().starts_with("# "), "{name} has no title");
            }
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn every_topic_file_is_short() {
        assert_eq!(TOPICS.len(), 27);
        for (name, text) in TOPICS {
            let n = text.chars().count();
            assert!(n <= TOPIC_LIMIT, "{name} has {n} characters");
            assert!(n > 200, "{name} is nearly empty");
        }
    }

    #[test]
    fn an_unknown_topic_lists_the_topics() {
        let (s, d) = settings("unknown", false);
        let e = topic(&s, "drums").unwrap_err();
        assert!(e.starts_with("No guide topic 'drums'. The topics are: running, song, "), "{e}");
        assert!(e.contains("named_patterns") && e.ends_with("user, projects."), "{e}");
        // a name can't reach a file outside the folder
        std::fs::write(d.join("secret.md"), "secret").unwrap();
        for bad in ["../secret", "..\\secret", "", "a/b"] {
            assert!(topic(&s, bad).is_err(), "{bad}");
        }
        // the name's case, a file ending and a space or - for _ are all read
        for same in ["Named Patterns", "named-patterns", "named_patterns.md", " named_patterns "] {
            assert_eq!(topic(&s, same), topic(&s, "named_patterns"), "{same}");
        }
        assert_eq!(topic(&s, "index").unwrap(), index(&s));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_word_bank_is_hidden_where_it_is_off() {
        let (off, d) = settings("wb_off", false);
        let i = index(&off);
        assert!(!i.contains("word_bank") && !i.contains("word-bank") && !i.contains("`words`"), "{i}");
        assert!(!topics(&off).contains(&"word_bank".to_string()));
        let e = topic(&off, "word_bank").unwrap_err();
        assert!(e.starts_with("No guide topic 'word_bank'.") && !e.contains("word_bank,") && !e.contains("words place"), "{e}");
        for name in topics(&off) {
            let t = topic(&off, &name).unwrap();
            assert!(!t.contains("words place") && !t.contains("word-bank"), "{name} shows the word bank");
        }
        let _ = std::fs::remove_dir_all(d);

        let (on, d) = settings("wb_on", true);
        assert!(index(&on).contains("- `word_bank`:"));
        assert!(topics(&on).contains(&"word_bank".to_string()));
        assert!(topic(&on, "word_bank").unwrap().contains("words place"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_code_folders_files_come_first() {
        let (mut s, d) = settings("disk", false);
        s.code = d.join("code");
        let g = s.code.join("docs").join("guide");
        std::fs::create_dir_all(&g).unwrap();
        std::fs::write(g.join("index.md"), "# Index on disk\n\n- `tracks`: a\n<!-- word-bank -->\n- `word_bank`: b\n<!-- /word-bank -->\n- `extra`: c\n").unwrap();
        std::fs::write(g.join("tracks.md"), "# Tracks on disk\n<!-- word-bank -->\nsecret\n<!-- /word-bank -->\n").unwrap();
        std::fs::write(g.join("extra.md"), "# A topic only on disk\n").unwrap();
        assert_eq!(index(&s), "# Index on disk\n\n- `tracks`: a\n- `extra`: c\n");
        assert_eq!(topic(&s, "tracks").unwrap(), "# Tracks on disk\n");
        assert_eq!(topic(&s, "extra").unwrap(), "# A topic only on disk\n");
        // a topic with no file there is the built one
        assert!(topic(&s, "clips").unwrap().starts_with("# Clips"));
        assert_eq!(topics(&s).last().map(String::as_str), Some("extra"));
        let _ = std::fs::remove_dir_all(d);
    }
}
